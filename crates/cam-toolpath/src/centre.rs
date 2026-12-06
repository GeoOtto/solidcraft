//! Entries into metal with a tool whose end does not cut to the centre
//! (`Tool.centre_cutting == Some(false)`): each is named as a
//! [`FindingKind::NotCentreCutting`] finding. The toolpath itself is never changed (George's
//! rule: make the toolpath, name the problem). A tool marked `None` (not known) or `Some(true)`
//! gets nothing.

use solidcraft_cam_model::{EntryKind, Finding, FindingKind, Move, MoveKind, Tool};

/// How far down (mm) a move must go to count as going down.
const DOWN: f64 = 1e-6;

/// Whether `tool` is known not to cut at the centre.
pub fn not_centre_cutting(tool: &Tool) -> bool {
    tool.centre_cutting == Some(false)
}

/// One finding for each entry in `moves` that takes the tool's centre down into metal: a run of
/// feed moves each going down, ending below `top` (the operation's top: going down to it is in
/// air) at a point no earlier flat cut at that depth came within the tool's radius of (else the
/// centre lands where the metal is already cut: a link, not an entry). Named at the run's lowest
/// point, with how it goes down (any helical arc: a helix; all straight down on one spot: a
/// plunge; else a ramp). Empty unless `tool` is known not to cut at the centre.
pub fn entries(moves: &[Move], tool: &Tool, top: f64) -> Vec<Finding> {
    if !not_centre_cutting(tool) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut prev: Option<[f64; 3]> = None;
    // The run going down now: where it started, whether it had an arc, whether it moved sideways.
    let mut run: Option<([f64; 3], bool, bool)> = None;
    let r = tool.diameter / 2.0;
    let close = |run: &mut Option<([f64; 3], bool, bool)>, end: Option<[f64; 3]>, done: &[Move], out: &mut Vec<Finding>| {
        if let (Some((_, arc, sideways)), Some(end)) = (run.take(), end)
            && end[2] < top - DOWN
            && !cut_near(done, end, r)
        {
            let entry = if arc {
                EntryKind::Helix
            } else if sideways {
                EntryKind::Ramp
            } else {
                EntryKind::Plunge
            };
            out.push(Finding { at: end, kind: FindingKind::NotCentreCutting { entry } });
        }
    };
    for (i, m) in moves.iter().enumerate() {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let down = !matches!(m.kind, MoveKind::Rapid) && prev.is_some_and(|p| m.to[2] < p[2] - DOWN);
        if down {
            let Some(p) = prev else { continue };
            let arc = matches!(m.kind, MoveKind::Arc { .. });
            let (start, had_arc, sideways) = run.unwrap_or((p, false, false));
            let moved = (m.to[0] - start[0]).abs() > DOWN || (m.to[1] - start[1]).abs() > DOWN || arc;
            run = Some((start, had_arc || arc, sideways || moved));
        } else {
            close(&mut run, prev, &moves[..i], &mut out);
        }
        prev = Some(m.to);
    }
    close(&mut run, prev, moves, &mut out);
    out
}

/// Whether a flat feed move among `done` at `p`'s height passes closer than `r` to `p` in the
/// plane: the tool's centre landing at `p` lands on metal already cut.
fn cut_near(done: &[Move], p: [f64; 3], r: f64) -> bool {
    let mut from: Option<[f64; 3]> = None;
    for m in done {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(a) = from
            && !matches!(m.kind, MoveKind::Rapid)
            && (a[2] - p[2]).abs() <= DOWN
            && (m.to[2] - p[2]).abs() <= DOWN
            && plane_distance(a, m, p) < r - DOWN
        {
            return true;
        }
        from = Some(m.to);
    }
    false
}

/// The distance in the plane from `p` to the move `m` starting at `a`.
fn plane_distance(a: [f64; 3], m: &Move, p: [f64; 3]) -> f64 {
    let d = |u: [f64; 3], v: [f64; 3]| (u[0] - v[0]).hypot(u[1] - v[1]);
    let b = m.to;
    match m.kind {
        MoveKind::Arc { center, ccw, .. } => {
            let radius = d(a, center);
            let angle = |q: [f64; 3]| (q[1] - center[1]).atan2(q[0] - center[0]);
            let tau = std::f64::consts::TAU;
            // Sweeps measured the arc's way round from its start.
            let along = |q: [f64; 3]| {
                let t = if ccw { angle(q) - angle(a) } else { angle(a) - angle(q) };
                t.rem_euclid(tau)
            };
            if d(p, center) > DOWN && along(p) <= along(b) + 1e-12 { (d(p, center) - radius).abs() } else { d(p, a).min(d(p, b)) }
        }
        _ => {
            let (ux, uy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = ux * ux + uy * uy;
            let t = if len2 > 0.0 { (((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            (p[0] - a[0] - t * ux).hypot(p[1] - a[1] - t * uy)
        }
    }
}
