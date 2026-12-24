//! A moves file: read, converted to millimetres and the tool tip, and checked move by move.

use solidcraft_cam_model::{DrillCycle, Move, MoveKind, Vec3};

use crate::{MAX_LENGTH, MAX_LOCKED_MOVES, MAX_RATE, dot, norm, scaled};

/// How far an arc's start and end may be from the same radius, mm.
pub const ARC_TOLERANCE: f64 = 0.001;
/// How far a direction's length may be from 1.
const UNIT_TOLERANCE: f64 = 1e-6;

fn unit(what: &str, v: Vec3) -> Result<Vec3, String> {
    let n = norm(&v);
    if n.is_finite() && (n - 1.0).abs() <= UNIT_TOLERANCE { Ok(scaled(v, 1.0 / n)) } else { Err(format!("{what} is not a unit direction")) }
}

fn point(what: &str, p: Vec3) -> Result<Vec3, String> {
    if p.iter().all(|c| c.is_finite() && c.abs() <= MAX_LENGTH) { Ok(p) } else { Err(format!("{what} is not a usable point")) }
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Whether `n` is one of the six main directions (an arc in G17, G18 or G19).
fn main_plane(n: Vec3) -> bool {
    let ones = n.iter().filter(|c| (c.abs() - 1.0).abs() <= UNIT_TOLERANCE).count();
    let zeros = n.iter().filter(|c| c.abs() <= UNIT_TOLERANCE).count();
    ones == 1 && zeros == 2
}

/// Distance from `c` to `p` measured in the plane normal to `n`.
fn radius_in_plane(p: Vec3, c: Vec3, n: Vec3) -> f64 {
    let d = sub(p, c);
    let along = dot(&d, &n);
    norm(&sub(d, scaled(n, along)))
}

/// Reads `raw` (a JSON list of moves in the job's units, `k` mm each) into tip moves in mm.
/// `lift` is how far the given point sits above the tip along the tool axis (the corner radius
/// for a centre-point source, 0 for a tip). `multi_axis`: the tool axis may change; otherwise
/// every axis must be +Z and arcs lie in a main plane.
pub(crate) fn convert(raw: &[u8], k: f64, lift: f64, multi_axis: bool) -> Result<Vec<Move>, String> {
    let list: Vec<serde_json::Value> = serde_json::from_slice(raw).map_err(|e| format!("its moves file is not a list of moves ({e})"))?;
    if list.is_empty() {
        return Err("its moves file holds no moves".into());
    }
    if list.len() > MAX_LOCKED_MOVES {
        return Err(format!("it has more than {MAX_LOCKED_MOVES} moves"));
    }
    let mut out: Vec<Move> = Vec::with_capacity(list.len());
    for (i, v) in list.into_iter().enumerate() {
        let n = i + 1;
        let m: Move = serde_json::from_value(v).map_err(|e| format!("move {n} can't be read ({e})"))?;
        if n == 1 && !matches!(m.kind, MoveKind::Rapid) {
            return Err("its first move must be a rapid".into());
        }
        let axis = unit(&format!("move {n}'s tool axis"), m.axis)?;
        if !multi_axis && (axis[2] - 1.0).abs() > UNIT_TOLERANCE {
            return Err(format!("move {n} tilts the tool, but the operation is not multi-axis"));
        }
        let shift = scaled(axis, lift);
        let to = sub(point(&format!("move {n}'s end"), scaled(m.to, k))?, shift);
        let feed = m.feed * k;
        let cutting = |feed: f64| {
            if feed.is_finite() && feed > 0.0 && feed <= MAX_RATE {
                Ok(feed)
            } else {
                Err(format!("move {n}'s feed must be above 0 and at most {MAX_RATE} mm/min"))
            }
        };
        let (kind, feed) = match m.kind {
            MoveKind::Rapid => (MoveKind::Rapid, 0.0),
            MoveKind::Linear => (MoveKind::Linear, cutting(feed)?),
            MoveKind::Arc { center, normal, ccw } => {
                let start = out.last().map(|p| p.to).ok_or_else(|| format!("move {n} is an arc with no move before it"))?;
                let normal = unit(&format!("move {n}'s arc normal"), normal)?;
                if !multi_axis && !main_plane(normal) {
                    return Err(format!("move {n} is an arc outside the XY, XZ and YZ planes"));
                }
                let center = sub(point(&format!("move {n}'s arc centre"), scaled(center, k))?, shift);
                let (r0, r1) = (radius_in_plane(start, center, normal), radius_in_plane(to, center, normal));
                if (r0 - r1).abs() > ARC_TOLERANCE || r0 <= ARC_TOLERANCE {
                    return Err(format!("move {n} is an arc whose start and end are not on one circle ({r0:.4} and {r1:.4} mm)"));
                }
                (MoveKind::Arc { center, normal, ccw }, cutting(feed)?)
            }
            MoveKind::Cycle { cycle, depth, retract } => {
                if lift != 0.0 {
                    return Err(format!("move {n} is a drilling cycle given at the tool's centre; give cycles at the tip"));
                }
                if multi_axis {
                    return Err(format!("move {n} is a drilling cycle in a multi-axis operation"));
                }
                let (depth, retract) = (depth * k, retract * k);
                if !(depth.is_finite() && depth > 0.0 && depth <= MAX_LENGTH) {
                    return Err(format!("move {n}'s cycle depth must be above 0"));
                }
                if !(retract.is_finite() && retract.abs() <= MAX_LENGTH && retract >= to[2]) {
                    return Err(format!("move {n}'s cycle R plane must be at or above the hole's top"));
                }
                let cycle = match cycle {
                    DrillCycle::Peck { peck } | DrillCycle::ChipBreak { peck } if !(peck.is_finite() && peck * k > 0.0) => {
                        return Err(format!("move {n}'s peck must be above 0"));
                    }
                    DrillCycle::Peck { peck } => DrillCycle::Peck { peck: peck * k },
                    DrillCycle::ChipBreak { peck } => DrillCycle::ChipBreak { peck: peck * k },
                    DrillCycle::Drill { dwell_s } | DrillCycle::Bore { dwell_s } if !(dwell_s.is_finite() && dwell_s >= 0.0) => {
                        return Err(format!("move {n}'s dwell must not be negative"));
                    }
                    other => other,
                };
                (MoveKind::Cycle { cycle, depth, retract }, cutting(feed)?)
            }
            // Probing cycles are ours to write (a Probe operation), never an imported list's; an
            // imported list is the tool's own path, so it carries no cutter compensation span.
            MoveKind::TextEngrave { .. }
            | MoveKind::Section { .. }
            | MoveKind::ProbeMove
            | MoveKind::Probe { .. }
            | MoveKind::Manual { .. }
            | MoveKind::Compensation { .. } => {
                return Err(format!("move {n} is not a rapid, line, arc or drilling cycle"));
            }
        };
        out.push(Move { role: solidcraft_cam_model::MoveRole::Auto, kind, to, axis, feed });
    }
    Ok(out)
}

/// The lowest and highest corner of every move's end.
pub(crate) fn bounds(moves: &[Move]) -> [Vec3; 2] {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for m in moves {
        for i in 0..3 {
            lo[i] = lo[i].min(m.to[i]);
            hi[i] = hi[i].max(m.to[i]);
        }
    }
    [lo, hi]
}
