//! What can be checked of a posted program on its machine before anyone knows where its work
//! offsets sit on the table: the shop probes them at the machine, and no setup holds them yet.
//!
//! - The rotaries' joints do not depend on where an offset sits (their words are the joints), so
//!   B and C are checked against their travel exactly, line by line.
//! - A `G53` move is in machine coordinates, so it is checked against the travel exactly.
//! - A move in a work offset (`G54`..) reaches `O + w + L·Z` on each linear axis: the program fits
//!   the travel for every `O` inside a window, worked out per offset and axis from the farthest
//!   the program reaches each way. "G54 X must be between −737 and −117 mm" is a check the
//!   setup person can hold the probed offset to. A window with nothing in it (the program spans
//!   more than the axis travels) is a finding of its own.
//! - Under `G254` and `G234` the offset turns with the table, so where the head goes depends on
//!   the offset's place in every direction at once: with the rotaries where the line has them,
//!   each linear joint is `c + g·O` for the offset's place `O` (the replay is run once more per
//!   direction of `O` to find `g`). Those slanted limits narrow the offset's windows to a box
//!   every place in which keeps every tilted move within the travel too (when a tilt ties X, Y
//!   and Z together the box is smaller than each axis's full reach: it is shrunk until its
//!   corners pass). A line whose samples don't line up between the runs, or whose offset has
//!   more than [`MAX_TILTS`] table angles (a simultaneous `G234` program), is listed as not
//!   checked, with why. Their rotaries are checked as ever.
//!
//! Which joints count as machine positions is decided joint by joint ([`super::JointFrom`]): after
//! `G53 Z0.` the X and Y joints still hold the last work move's reach, and Z holds a machine value
//! until a work word sets it again (likewise after `G28` and a tool change).
//!
//! Arcs and turning moves are sampled as [`super::replay`] samples them, within `chord_tol`: each
//! window is shrunk by `chord_tol` at both ends, so it is never generous. The windows rest on the
//! tool lengths given ([`WINDOWS_ASSUME`] says so wherever they are shown).

use solidcraft_cam_model::{AxisKind, Machine, NcMode, NcReadBack, WorkOffset};

use super::JointSample;
use super::replay::{JointFrom, NotChecked, Replay, ReplayOptions, replay};

/// Where an offset must sit on one linear axis (mm, machine coordinates as the control holds
/// it) for every move made in it to stay within that axis's travel.
#[derive(Clone, Debug, PartialEq)]
pub struct OffsetWindow {
    pub offset: WorkOffset,
    pub axis: char,
    /// The lowest and highest value the offset may hold. `lowest > highest` means no value fits:
    /// the program reaches farther along this axis than the axis travels.
    pub lowest: f64,
    pub highest: f64,
    /// The lines that reach farthest each way (the low end of travel, the high end).
    pub low_line: usize,
    pub high_line: usize,
}

impl OffsetWindow {
    /// Whether any offset value fits.
    pub fn fits(&self) -> bool {
        self.lowest <= self.highest
    }
}

/// An axis past its travel on a line, where that does not depend on the offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct PastTravel {
    pub axis: char,
    /// The joint value (mm or radians) and the limit it passes.
    pub value: f64,
    pub limit: f64,
    pub line: usize,
}

/// Said beside the windows wherever they are shown: they rest on the tools' lengths as the tool
/// list gives them.
pub const WINDOWS_ASSUME: &str =
    "These ranges take each tool's length from the tool list; a tool set longer or shorter on the machine moves its Z range by the difference.";

/// The result of [`fit`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PostedFit {
    /// Rotaries, and linear axes under `G53`: each stretch past a limit, at its first line.
    pub past: Vec<PastTravel>,
    /// One per work offset used and linear axis, in the order the offsets are first used.
    pub windows: Vec<OffsetWindow>,
    pub not_checked: Vec<NotChecked>,
}

/// Checks `program` on `machine` with each length offset's tool length (`tool_lengths`, mm,
/// gauge line to tip), as far as it can without the offsets' places.
///
/// # Errors
/// A machine or options [`replay`] refuses.
pub fn fit(program: &NcReadBack, machine: &Machine, options: &ReplayOptions, cancel: &dyn Fn() -> bool) -> Result<PostedFit, String> {
    // Every offset at machine zero: a Work sample's linear joints are then the reach `w + L·Z`.
    let mut used: Vec<WorkOffset> = Vec::new();
    for m in &program.motions {
        if let NcMode::Work { offset } | NcMode::Dwo { offset } | NcMode::Tcpc { offset } = m.mode
            && !used.contains(&offset)
        {
            used.push(offset);
        }
    }
    let zeroed = ReplayOptions { offsets: used.iter().map(|o| (*o, [0.0; 3])).collect(), ..options.clone() };
    let r = replay(program, machine, &zeroed, cancel)?;
    // The same with every offset moved 1 mm along X, Y, then Z: a turned joint's change is how it
    // follows the offset's place.
    let moved: Vec<Replay> = if r.from.iter().flatten().any(|f| matches!(f, JointFrom::Turned(_))) {
        let mut out = Vec::with_capacity(3);
        for k in 0..3 {
            let mut unit = [0.0; 3];
            unit[k] = 1.0;
            let shifted = ReplayOptions { offsets: used.iter().map(|o| (*o, unit)).collect(), ..options.clone() };
            out.push(replay(program, machine, &shifted, cancel)?);
        }
        out
    } else {
        Vec::new()
    };
    let aligned = |k: usize| -> Option<[&JointSample; 3]> {
        let s0 = r.samples.get(k)?;
        let mut out = [s0; 3];
        for (slot, m) in out.iter_mut().zip(&moved) {
            let sk = m.samples.get(k)?;
            if sk.line != s0.line || m.samples.len() != r.samples.len() {
                return None;
            }
            *slot = sk;
        }
        (moved.len() == 3).then_some(out)
    };
    // Lines along which the table turns (their samples' rotary joints differ): each sample has a
    // tilt of its own.
    let rotary: Vec<bool> = machine.head_axes.iter().chain(machine.table_axes.iter()).map(|a| a.kind == AxisKind::Rotary).collect();
    let mut turning: Vec<usize> = Vec::new();
    for pair in r.samples.windows(2) {
        let [p, q] = pair else { continue };
        if p.line == q.line
            && !turning.contains(&q.line)
            && p.joints.iter().zip(&q.joints).zip(&rotary).any(|((a, b), r)| *r && (a - b).abs() > 1.0e-9)
        {
            turning.push(q.line);
        }
    }
    // Per offset: each turned joint's limits, `tmin <= c + g·O <= tmax`.
    let mut slanted: Vec<(WorkOffset, Slant)> = Vec::new();

    let all: Vec<&solidcraft_cam_model::Axis> = machine.head_axes.iter().chain(machine.table_axes.iter()).collect();
    let mut out = PostedFit { not_checked: r.not_checked, ..PostedFit::default() };
    // Per axis, whether the last sample was past a limit (a stretch is reported once).
    let mut was_past = vec![false; all.len()];
    // Per (offset, axis index): lowest reach and its line, highest reach and its line.
    let mut reach: Vec<(WorkOffset, usize, (f64, usize), (f64, usize))> = Vec::new();
    let mut turned: Vec<usize> = Vec::new();
    for (k, (s, from)) in r.samples.iter().zip(&r.from).enumerate() {
        // A dogleg rapid's corner carries the joint sources from after the move, and every axis
        // stays between the move's two ends, so the corner adds nothing and is skipped (an arc's
        // samples stay: its far side reaches past its ends).
        if s.rapid && s.straight && r.samples.get(k + 1).is_some_and(|n| n.line == s.line && n.rapid && n.straight && !n.starts_run) {
            continue;
        }
        for (i, a) in all.iter().enumerate() {
            let v = s.joints[i];
            let from = from.get(i).copied();
            if a.kind == AxisKind::Rotary || from == Some(JointFrom::Machine) {
                let limit = match (a.limits.min, a.limits.max) {
                    (Some(lo), _) if v < lo - 1e-9 => Some(lo),
                    (_, Some(hi)) if v > hi + 1e-9 => Some(hi),
                    _ => None,
                };
                if let Some(limit) = limit
                    && !was_past[i]
                {
                    out.past.push(PastTravel { axis: a.address, value: v, limit, line: s.line });
                }
                was_past[i] = limit.is_some();
                continue;
            }
            was_past[i] = false;
            match from {
                Some(JointFrom::Offset(offset)) => {
                    // The joint is the offset plus the reach along the axis's own sign.
                    let sign = a.direction.iter().copied().find(|d| d.abs() > 0.5).unwrap_or(1.0).signum();
                    let w = v * sign;
                    match reach.iter_mut().find(|(o, k, ..)| *o == offset && *k == i) {
                        Some((_, _, lo, hi)) => {
                            if w < lo.0 {
                                *lo = (w, s.line);
                            }
                            if w > hi.0 {
                                *hi = (w, s.line);
                            }
                        }
                        None => reach.push((offset, i, (w, s.line), (w, s.line))),
                    }
                }
                _ => {
                    // A held joint follows the offset it was placed in, whatever its own line says.
                    let placed = match from {
                        Some(JointFrom::Turned(offset)) => Some(offset),
                        _ => None,
                    };
                    let follows = placed.zip(aligned(k));
                    match (follows, a.limits.min, a.limits.max) {
                        (Some((offset, runs)), Some(lo), Some(hi)) => {
                            let g = [0, 1, 2].map(|d| runs[d].joints[i] - v);
                            slanted.push((offset, Slant { g, c: v, lo, hi, line: s.line, axis: i, turning: turning.contains(&s.line) }));
                        }
                        // No travel limits: nothing to check.
                        (Some(_), _, _) => {}
                        (None, _, _) => {
                            if !turned.contains(&s.line) {
                                turned.push(s.line);
                            }
                        }
                    }
                }
            }
        }
    }
    for line in turned {
        gap(&mut out.not_checked, line, "head positions under G254 or G234 (the replay could not follow how they move with the work offset)");
    }
    out.not_checked.sort_by_key(|n| (n.from, n.to));
    // Offsets in the order first used, axes in the machine's order.
    reach.sort_by_key(|(o, i, ..)| (used.iter().position(|u| u == o), *i));
    for (offset, i, lo, hi) in reach {
        let a = all[i];
        let sign = a.direction.iter().copied().find(|d| d.abs() > 0.5).unwrap_or(1.0).signum();
        // Travel in the offset's own direction along the axis.
        let (tmin, tmax) = match (a.limits.min, a.limits.max) {
            (Some(x), Some(y)) if sign > 0.0 => (x, y),
            (Some(x), Some(y)) => (-y, -x),
            _ => (f64::NEG_INFINITY, f64::INFINITY),
        };
        // Shrunk by the chord tolerance, so a sampled arc's far side never makes it generous.
        let tol = options.chord_tol;
        out.windows.push(OffsetWindow {
            offset,
            axis: a.address,
            lowest: tmin - lo.0 + tol,
            highest: tmax - hi.0 - tol,
            low_line: lo.1,
            high_line: hi.1,
        });
    }
    for (line, why) in narrow_by_slants(&mut out.windows, &slanted, &all, options.chord_tol, cancel) {
        gap(&mut out.not_checked, line, why);
    }
    out.not_checked.sort_by_key(|n| (n.from, n.to));
    Ok(out)
}

/// One turned joint's limit on the offset's place `O`: `lo <= c + g·O <= hi`.
#[derive(Clone, Copy, Debug)]
struct Slant {
    g: [f64; 3],
    c: f64,
    lo: f64,
    hi: f64,
    line: usize,
    /// The joint's axis, an index into the machine's axes.
    axis: usize,
    /// The table turns along this sample's line.
    turning: bool,
}

/// How far a window may reach when nothing else bounds it (mm): beyond any machine's travel.
const FAR: f64 = 1.0e5;

/// The register component (X, Y, Z) a linear axis holds.
fn component(address: char) -> Option<usize> {
    match address.to_ascii_uppercase() {
        'X' => Some(0),
        'Y' => Some(1),
        'Z' => Some(2),
        _ => None,
    }
}

/// The most distinct tilts (joint and direction of `g`) one offset's windows are fitted to: the
/// corners are found by trying every triple of limits, so the work grows as the cube of their
/// count. A simultaneous program (`G234`, the table turning on every move) has a tilt per sample:
/// past this, its turned lines are listed as not checked.
const MAX_TILTS: usize = 48;

/// Why a turned line is not checked when its offset has more than [`MAX_TILTS`].
const TOO_MANY_TILTS: &str = "head positions under G254 or G234 (too many table angles to fit the offset by)";

/// Why a turned line is not checked when the check was stopped before its offset was fitted.
const STOPPED_FITTING: &str = "head positions under G254 or G234 (stopped before they were fitted)";

/// A half-space `n·O <= d`, with the line its limit comes from (0 for a window's own end).
type Plane = ([f64; 3], f64, usize);

/// Narrows each offset's windows to places that also keep its turned moves within the travel.
/// Per offset, the windows (a box) and the slanted limits make a polyhedron. When a tilt ties the
/// register's components together (B other than 0 or ±90, C off the quarter turns) the
/// polyhedron's extent per axis is not a safe box: a place with each component inside its window
/// can still put the head past travel. So the box of extents is shrunk about the polyhedron's
/// centre until all 8 of its corners keep every limit, and every place inside the windows then
/// does. An empty polyhedron leaves every window of the offset not fitting, named by a tilted
/// line. Returns the lines listed as not checked instead, with why.
fn narrow_by_slants(
    windows: &mut Vec<OffsetWindow>,
    slanted: &[(WorkOffset, Slant)],
    all: &[&solidcraft_cam_model::Axis],
    tol: f64,
    cancel: &dyn Fn() -> bool,
) -> Vec<(usize, &'static str)> {
    let mut gaps = Vec::new();
    let mut offsets: Vec<WorkOffset> = Vec::new();
    for (o, _) in slanted {
        if !offsets.contains(o) {
            offsets.push(*o);
        }
    }
    for offset in offsets {
        let mine = || slanted.iter().filter(move |(o, _)| *o == offset).map(|(_, sl)| sl);
        // Every line first; past the cap, the lines along which the table turns (a tilt per
        // sample) are left out first, then all.
        let mut kept = group(mine());
        if kept.is_none() {
            gaps.extend(mine().filter(|sl| sl.turning).map(|sl| (sl.line, TOO_MANY_TILTS)));
            kept = group(mine().filter(|sl| !sl.turning));
        }
        let Some(kept) = kept else {
            gaps.extend(mine().filter(|sl| !sl.turning).map(|sl| (sl.line, TOO_MANY_TILTS)));
            continue;
        };
        if kept.is_empty() {
            continue;
        }
        let mut boxed = [(-FAR, FAR, 0usize, 0usize); 3];
        for w in windows.iter().filter(|w| w.offset == offset) {
            if let Some(k) = component(w.axis) {
                boxed[k] = (w.lowest, w.highest, w.low_line, w.high_line);
            }
        }
        let mut planes: Vec<Plane> = Vec::new();
        for (k, (lo, hi, ..)) in boxed.iter().enumerate() {
            let mut n = [0.0; 3];
            n[k] = 1.0;
            planes.push((n, *hi, 0));
            planes.push((n.map(|v| -v), -*lo, 0));
        }
        for (sl, least, most) in &kept {
            // c + g·O <= hi - tol for the greatest c, and c + g·O >= lo + tol for the least.
            planes.push((sl.g, sl.hi - tol - most.0, most.1));
            planes.push((sl.g.map(|v| -v), least.0 - sl.lo - tol, least.1));
        }
        let Ok(found) = corners(&planes, cancel) else {
            gaps.extend(mine().map(|sl| (sl.line, STOPPED_FITTING)));
            continue;
        };
        let fitted = (!found.is_empty()).then(|| safe_box(&found, &planes));
        for k in 0..3 {
            let address = all.iter().find(|a| a.kind == AxisKind::Linear && component(a.address) == Some(k)).map(|a| a.address);
            let Some(address) = address else { continue };
            let (lowest, highest, low_line, high_line) = match &fitted {
                Some((lo, hi, line_lo, line_hi)) => {
                    let (blo, bhi, bll, bhl) = boxed[k];
                    (
                        lo[k],
                        hi[k],
                        if line_lo[k] == 0 || lo[k] <= blo + 1.0e-9 { bll } else { line_lo[k] },
                        if line_hi[k] == 0 || hi[k] >= bhi - 1.0e-9 { bhl } else { line_hi[k] },
                    )
                }
                // Nothing fits: every window of this offset says so, at the tilted moves' line.
                None => {
                    let line = kept.first().map_or(0, |(s, ..)| s.line);
                    (1.0, 0.0, line, line)
                }
            };
            match windows.iter_mut().find(|w| w.offset == offset && w.axis == address) {
                Some(w) => {
                    w.lowest = lowest;
                    w.highest = highest;
                    w.low_line = low_line;
                    w.high_line = high_line;
                }
                None => windows.push(OffsetWindow { offset, axis: address, lowest, highest, low_line, high_line }),
            }
        }
    }
    gaps
}

/// One tilt's limit on a joint, with its least reach and greatest reach, each with its line.
type Group = (Slant, (f64, usize), (f64, usize));

/// The limits grouped per joint and direction of `g` (many samples share one tilt): each with
/// the least reach and its line (it binds the low end of travel) and the greatest and its line
/// (the high end). `None` past [`MAX_TILTS`] groups.
fn group<'s>(slants: impl Iterator<Item = &'s Slant>) -> Option<Vec<Group>> {
    let mut kept: Vec<Group> = Vec::new();
    for sl in slants {
        let same = |k: &Slant| k.axis == sl.axis && (0..3).all(|d| (k.g[d] - sl.g[d]).abs() < 1.0e-6);
        match kept.iter_mut().find(|(k, ..)| same(k)) {
            Some((_, least, most)) => {
                if sl.c < least.0 {
                    *least = (sl.c, sl.line);
                }
                if sl.c > most.0 {
                    *most = (sl.c, sl.line);
                }
            }
            None => {
                if kept.len() == MAX_TILTS {
                    return None;
                }
                kept.push((*sl, (sl.c, sl.line), (sl.c, sl.line)));
            }
        }
    }
    Some(kept)
}

/// Every corner of `{O : n·O <= d}` (three planes meeting, inside all the others), each with the
/// line of a slanted limit through it (0 when only window ends meet there). `Err` when `cancel`
/// says stop.
fn corners(planes: &[Plane], cancel: &dyn Fn() -> bool) -> Result<Vec<([f64; 3], usize)>, ()> {
    let eps = 1.0e-7;
    let n = planes.len();
    let mut out = Vec::new();
    for a in 0..n {
        if cancel() {
            return Err(());
        }
        for b in a + 1..n {
            for c in b + 1..n {
                let Some(p) = meet(planes[a], planes[b], planes[c]) else { continue };
                if planes.iter().all(|(nn, d, _)| dot(*nn, p) <= d + eps) {
                    let line = [planes[a].2, planes[b].2, planes[c].2].into_iter().find(|l| *l != 0).unwrap_or(0);
                    out.push((p, line));
                }
            }
        }
    }
    Ok(out)
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Least and greatest per register component, and the line limiting each.
type SafeBox = ([f64; 3], [f64; 3], [usize; 3], [usize; 3]);

/// The box of the polyhedron's extents (from its `corners`), shrunk about the corners' mean
/// (inside the polyhedron, which is convex) until its own 8 corners keep every plane: least and
/// greatest per register component, each with the line that limits it (0 for a window's end).
fn safe_box(corners: &[([f64; 3], usize)], planes: &[Plane]) -> SafeBox {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let mut line_lo = [0usize; 3];
    let mut line_hi = [0usize; 3];
    let mut centre = [0.0; 3];
    for (p, line) in corners {
        for k in 0..3 {
            if p[k] < lo[k] {
                lo[k] = p[k];
                line_lo[k] = *line;
            }
            if p[k] > hi[k] {
                hi[k] = p[k];
                line_hi[k] = *line;
            }
            centre[k] += p[k];
        }
    }
    let count = corners.len().max(1) as f64;
    let centre = centre.map(|v| v / count);
    // The largest t in [0, 1] for which centre + t·(corner − centre) keeps every plane, over the
    // box's 8 corners: each plane gives t <= (d − n·centre) / n·(corner − centre).
    let mut t = 1.0_f64;
    let mut binding = 0usize;
    for i in 0..8 {
        let q = [0, 1, 2].map(|k| if i & (1 << k) == 0 { lo[k] } else { hi[k] });
        let step = [q[0] - centre[0], q[1] - centre[1], q[2] - centre[2]];
        for (n, d, line) in planes {
            let along = dot(*n, step);
            if along > 1.0e-12 {
                let limit = ((d - dot(*n, centre)) / along).max(0.0);
                if limit < t {
                    t = limit;
                    binding = *line;
                }
            }
        }
    }
    if t < 1.0 {
        for k in 0..3 {
            lo[k] = centre[k] + t * (lo[k] - centre[k]);
            hi[k] = centre[k] + t * (hi[k] - centre[k]);
            line_lo[k] = binding;
            line_hi[k] = binding;
        }
    }
    (lo, hi, line_lo, line_hi)
}

/// Where three planes `n·O = d` meet, by Cramer's rule; `None` when two are parallel.
fn meet(a: Plane, b: Plane, c: Plane) -> Option<[f64; 3]> {
    let det3 = |r0: [f64; 3], r1: [f64; 3], r2: [f64; 3]| {
        r0[0] * (r1[1] * r2[2] - r1[2] * r2[1]) - r0[1] * (r1[0] * r2[2] - r1[2] * r2[0]) + r0[2] * (r1[0] * r2[1] - r1[1] * r2[0])
    };
    let (m0, m1, m2) = (a.0, b.0, c.0);
    let det = det3(m0, m1, m2);
    if det.abs() < 1.0e-12 {
        return None;
    }
    let col = |k: usize| {
        let mut r = [m0, m1, m2];
        r[0][k] = a.1;
        r[1][k] = b.1;
        r[2][k] = c.1;
        det3(r[0], r[1], r[2])
    };
    Some([col(0) / det, col(1) / det, col(2) / det])
}

/// Lists `line` for `why`, joined to a stretch for the same reason it runs on from.
fn gap(list: &mut Vec<NotChecked>, line: usize, why: &str) {
    if let Some(last) = list.iter_mut().rev().find(|n| n.why == why)
        && line <= last.to + 1
        && line >= last.from
    {
        last.to = last.to.max(line);
        return;
    }
    list.push(NotChecked { from: line, to: line, why: why.to_owned() });
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{Axis, NcAxes, NcMotion, NcMotionKind, RotaryLimits, Vec3};

    use super::*;

    const G54: WorkOffset = WorkOffset::Standard { number: 54 };
    const G55: WorkOffset = WorkOffset::Standard { number: 55 };

    fn axis(address: char, kind: AxisKind, direction: Vec3, min: f64, max: f64) -> Axis {
        Axis {
            address,
            kind,
            direction,
            pivot: [-300.0, -250.0, -450.0],
            limits: RotaryLimits { min: Some(min), max: Some(max) },
            model: None,
            near_limit: None,
        }
    }

    /// Head Z, Y, X travelling from home (0) down to −508, −508, −762 mm; with `table`, a UMC's B
    /// (−35 to +120 degrees) and C (continuous).
    fn machine(table: bool) -> Machine {
        let lin = |l, d, t: f64| axis(l, AxisKind::Linear, d, -t, 0.0);
        let mut table_axes = Vec::new();
        if table {
            table_axes.push(axis('B', AxisKind::Rotary, [0.0, -1.0, 0.0], -35f64.to_radians(), 120f64.to_radians()));
            let mut c = axis('C', AxisKind::Rotary, [0.0, 0.0, -1.0], 0.0, 0.0);
            c.limits = RotaryLimits { min: None, max: None };
            table_axes.push(c);
        }
        Machine {
            id: "m".into(),
            name: "test".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0], 508.0), lin('Y', [0.0, 1.0, 0.0], 508.0), lin('X', [1.0, 0.0, 0.0], 762.0)],
            table_axes,
            max_spindle_rpm: 8100.0,
            max_feed: 16510.0,
            rapid_feed: 25400.0,
            tool_change_position: None,
            tcpc: table,
            dynamic_work_offset: table,
            models: Vec::new(),
            rapid: Default::default(),
            spindle_gauge: [0.0; 3],
            pivot_measured: false,
            post_defaults: solidcraft_cam_model::PostOptions::default(),
            home_centre: None,
            proshop_resources: Vec::new(),
            tool_library: None,
            tool_setter: None,
            timing: Default::default(),
            table: None,
        }
    }

    fn mv(line: usize, mode: NcMode, x: f64, y: f64, z: f64, bc: Option<(f64, f64)>) -> NcMotion {
        let (b, c) = bc.map_or((None, None), |(b, c)| (Some(b.to_radians()), Some(c.to_radians())));
        NcMotion {
            line,
            section: None,
            kind: NcMotionKind::Linear,
            target: NcAxes { x: Some(x), y: Some(y), z: Some(z), b, c },
            mode,
            h: Some(1),
            feed: 500.0,
            spindle: 5000.0,
            spindle_on: true,
            tool: Some(1),
            unknown: Vec::new(),
        }
    }

    fn work(o: WorkOffset) -> NcMode {
        NcMode::Work { offset: o }
    }

    fn run(m: &Machine, motions: Vec<NcMotion>) -> PostedFit {
        let options = ReplayOptions { tool_lengths: vec![(1, 100.0)], ..ReplayOptions::default() };
        fit(&NcReadBack { motions, findings: Vec::new(), resolution: 0.0, sections: Vec::new() }, m, &options, &|| false).unwrap()
    }

    fn near(w: &OffsetWindow, lowest: f64, highest: f64) -> bool {
        (w.lowest - lowest).abs() < 1e-9 && (w.highest - highest).abs() < 1e-9
    }

    fn window(f: &PostedFit, o: WorkOffset, axis: char) -> &OffsetWindow {
        f.windows.iter().find(|w| w.offset == o && w.axis == axis).unwrap()
    }

    #[test]
    fn each_offset_gets_the_window_it_must_be_probed_in_from_the_farthest_moves() {
        // G54: X from −50 to +100, Y 0 to 20, Z −10 to 50 with a 100 mm tool. X travels −762..0, so
        // G54 X fits from −762 + 50 = −712 up to 0 − 100 = −100. Z reaches 90..150: −598..−150.
        // Each end comes in by the 0.01 mm chord tolerance.
        let f = run(
            &machine(false),
            vec![mv(1, work(G54), -50.0, 0.0, 50.0, None), mv(2, work(G54), 100.0, 20.0, -10.0, None), mv(3, work(G55), 0.0, 0.0, 0.0, None)],
        );
        let x = window(&f, G54, 'X');
        assert!(near(x, -711.99, -100.01) && (x.low_line, x.high_line) == (1, 2), "{x:?}");
        assert!(x.fits());
        let z = window(&f, G54, 'Z');
        assert!(near(z, -597.99, -150.01) && (z.low_line, z.high_line) == (2, 1), "{z:?}");
        // G55's one move, at its own zero: X anywhere in the travel.
        assert!(near(window(&f, G55, 'X'), -761.99, -0.01));
        assert_eq!(f.windows.len(), 6);
        assert!(f.past.is_empty() && f.not_checked.is_empty());
    }

    #[test]
    fn a_program_wider_than_the_travel_has_no_window() {
        // 800 mm of X on a 762 mm axis.
        let f = run(&machine(false), vec![mv(1, work(G54), -400.0, 0.0, 0.0, None), mv(2, work(G54), 400.0, 0.0, 0.0, None)]);
        let x = window(&f, G54, 'X');
        assert!(!x.fits() && (x.lowest - x.highest - 38.02).abs() < 1e-9, "{x:?}");
    }

    #[test]
    fn g53_moves_and_the_rotaries_are_checked_exactly_once_per_stretch() {
        let m = machine(true);
        let mut up = mv(2, NcMode::Machine, 0.0, 0.0, 5.0, None);
        up.target = NcAxes { z: Some(5.0), ..NcAxes::default() };
        let f = run(
            &m,
            vec![
                mv(1, work(G54), 0.0, 0.0, 10.0, Some((0.0, 0.0))),
                up,
                mv(3, work(G54), 0.0, 0.0, 10.0, Some((130.0, 0.0))),
                mv(4, work(G54), 5.0, 0.0, 10.0, Some((130.0, 0.0))),
                mv(5, work(G54), 5.0, 0.0, 10.0, Some((90.0, 0.0))),
                mv(6, work(G54), 5.0, 0.0, 10.0, Some((-40.0, 720.0))),
            ],
        );
        let past: Vec<(char, usize)> = f.past.iter().map(|p| (p.axis, p.line)).collect();
        // G53 Z+5 is above home; B 130 on lines 3-4 once; B −40 on line 6. C has no limits.
        assert_eq!(past, vec![('Z', 2), ('B', 3), ('B', 6)]);
        assert!((f.past[1].limit - 120f64.to_radians()).abs() < 1e-12);
    }

    #[test]
    fn under_g254_and_g234_the_rotaries_are_checked_and_the_head_joins_the_windows() {
        let m = machine(true);
        let dwo = NcMode::Dwo { offset: G54 };
        let tcpc = NcMode::Tcpc { offset: G54 };
        // The table turns on a rapid (a feed that turns it under G254 is named on its own).
        let mut turn = mv(2, dwo, 0.0, 0.0, 10.0, Some((90.0, 0.0)));
        turn.kind = NcMotionKind::Rapid;
        let f = run(
            &m,
            vec![
                mv(1, work(G54), 0.0, 0.0, 10.0, Some((0.0, 0.0))),
                turn,
                mv(3, dwo, 10.0, 0.0, 10.0, Some((90.0, 0.0))),
                mv(4, tcpc, 10.0, 0.0, 10.0, Some((125.0, 0.0))),
            ],
        );
        assert_eq!(f.past.iter().map(|p| (p.axis, p.line)).collect::<Vec<_>>(), vec![('B', 4)]);
        // The head under G254 is checked now, through the offset's windows. Line 4 turns B under
        // G234, a table angle per sample: past the cap it is listed as not checked.
        assert_eq!(f.not_checked.len(), 1, "{:?}", f.not_checked);
        assert_eq!((f.not_checked[0].from, f.not_checked[0].to), (4, 4));
        assert!(f.not_checked[0].why.contains("too many table angles"));
        assert_eq!(f.windows.len(), 3);
    }

    #[test]
    fn a_tilt_that_ties_x_and_z_together_gets_a_box_whose_corners_all_keep_the_travel() {
        // B-30 under G254 mixes the register's X and Z in the head's X and Z: the extent per axis
        // alone would let a corner of the box put the head past travel. Every corner is replayed.
        let m = machine(true);
        let dwo = NcMode::Dwo { offset: G54 };
        let mut turn = mv(2, dwo, 120.0, 0.0, 30.0, Some((-30.0, 0.0)));
        turn.kind = NcMotionKind::Rapid;
        let motions = vec![
            mv(1, work(G54), 0.0, 0.0, 10.0, Some((0.0, 0.0))),
            mv(2, work(G54), 300.0, 200.0, 10.0, Some((0.0, 0.0))),
            turn,
            mv(4, dwo, -150.0, 80.0, 60.0, Some((-30.0, 0.0))),
            mv(5, dwo, 150.0, -80.0, -30.0, Some((-30.0, 0.0))),
        ];
        let program = NcReadBack { motions: motions.clone(), findings: Vec::new(), resolution: 0.0, sections: Vec::new() };
        let f = run(&m, motions);
        assert!(f.not_checked.is_empty(), "{:?}", f.not_checked);
        assert!(f.windows.iter().all(OffsetWindow::fits), "{:?}", f.windows);
        for i in 0..8 {
            let mut o = [0.0; 3];
            for w in &f.windows {
                let k = component(w.axis).unwrap();
                o[k] = if i & (1 << k) == 0 { w.lowest } else { w.highest };
            }
            let past = worst_past(&m, &program, o);
            assert!(past <= 1.0e-6, "corner {i} {o:?} passes travel by {past}");
        }
    }

    #[test]
    fn a_simultaneous_program_with_thousands_of_table_angles_finishes_and_lists_them() {
        // 5000 lines under G234, C a step further on each: a table angle per line. The fit must not
        // try every triple of 10 000 limits; the lines are listed as not checked.
        let m = machine(true);
        let tcpc = NcMode::Tcpc { offset: G54 };
        let mut motions = vec![mv(1, work(G54), 0.0, 0.0, 10.0, Some((30.0, 0.0)))];
        for k in 0..5000 {
            let c = 0.07 * (k + 1) as f64;
            motions.push(mv(k + 2, tcpc, 20.0, 0.0, 10.0, Some((30.0, c))));
        }
        let started = std::time::Instant::now();
        let f = run(&m, motions);
        assert!(started.elapsed().as_secs_f64() < 20.0, "{:?}", started.elapsed());
        assert!(f.not_checked.iter().any(|n| n.why.contains("too many table angles") && n.to - n.from > 4000), "{:?}", f.not_checked);
    }

    /// The largest amount any linear joint passes its travel by, over a replay with G54 at `o`.
    fn worst_past(m: &Machine, program: &NcReadBack, o: [f64; 3]) -> f64 {
        let options = ReplayOptions { tool_lengths: vec![(1, 100.0)], offsets: vec![(G54, o)], ..ReplayOptions::default() };
        let r = replay(program, m, &options, &|| false).unwrap();
        let all: Vec<&Axis> = m.head_axes.iter().chain(m.table_axes.iter()).collect();
        let mut worst = f64::NEG_INFINITY;
        for (s, from) in r.samples.iter().zip(&r.from) {
            for (i, a) in all.iter().enumerate() {
                if a.kind != AxisKind::Linear || from[i] == JointFrom::Machine {
                    continue;
                }
                let (lo, hi) = (a.limits.min.unwrap(), a.limits.max.unwrap());
                worst = worst.max(lo - s.joints[i]).max(s.joints[i] - hi);
            }
        }
        worst
    }

    #[test]
    fn a_tilted_place_held_through_g53_z0_keeps_the_offset_it_was_set_in() {
        // Every tilt ends with G255 and G53 Z0.: X and Y stay where the tilted moves left them.
        let dwo = |o| NcMode::Dwo { offset: o };
        let f = run(&machine(true), vec![mv(1, dwo(G54), 0.0, 0.0, 50.0, Some((90.0, 0.0))), mv(2, dwo(G54), 40.0, 20.0, 50.0, None), g53_z0(3)]);
        assert!(f.not_checked.is_empty(), "{:?}", f.not_checked);
        assert!(f.windows.iter().all(|w| w.offset == G54 && w.fits()), "{:?}", f.windows);
        // The next offset's rotary block does not take the held X and Y as its own.
        let mut turn = mv(4, work(G55), 0.0, 0.0, 0.0, Some((0.0, 0.0)));
        turn.kind = NcMotionKind::Rapid;
        turn.target = NcAxes { b: Some(0.0), c: Some(0.0), ..NcAxes::default() };
        let g =
            run(&machine(true), vec![mv(1, dwo(G54), 0.0, 0.0, 50.0, Some((90.0, 0.0))), mv(2, dwo(G54), 40.0, 20.0, 50.0, None), g53_z0(3), turn]);
        assert!(g.not_checked.is_empty(), "{:?}", g.not_checked);
        assert!(g.windows.iter().all(|w| w.offset == G54), "{:?}", g.windows);
    }

    #[test]
    fn a_tilted_stretch_narrows_the_window_to_where_its_moves_stay_in_travel() {
        // G54 at B0 near its zero, then 150 mm out along the part's +X at B90 under G254 (the +X
        // side faces up: the head reaches down the part's X, so G54 X and Z meet the tilt's limits).
        let m = machine(true);
        let dwo = NcMode::Dwo { offset: G54 };
        let mut turn = mv(2, dwo, 150.0, 0.0, 40.0, Some((90.0, 0.0)));
        turn.kind = NcMotionKind::Rapid;
        let motions = vec![
            mv(1, work(G54), 0.0, 0.0, 10.0, Some((0.0, 0.0))),
            turn,
            mv(3, dwo, 150.0, 60.0, 40.0, Some((90.0, 0.0))),
            mv(4, dwo, 150.0, -60.0, -20.0, Some((90.0, 0.0))),
        ];
        let program = NcReadBack { motions: motions.clone(), findings: Vec::new(), resolution: 0.0, sections: Vec::new() };
        let flat = run(&m, vec![motions[0].clone()]);
        let f = run(&m, motions);
        assert!(f.not_checked.is_empty(), "{:?}", f.not_checked);
        // Narrower than the B0 move alone gives, on some axis, and named by a tilted line.
        let narrowed = f.windows.iter().filter(|w| {
            let w0 = window(&flat, G54, w.axis);
            (w.lowest > w0.lowest + 1.0e-6 && w.low_line >= 2) || (w.highest < w0.highest - 1.0e-6 && w.high_line >= 2)
        });
        assert!(narrowed.count() > 0, "{:?}\n{:?}", f.windows, flat.windows);
        assert!(f.windows.iter().all(OffsetWindow::fits), "{:?}", f.windows);
        // Every limit here moves one register component alone, so the box of windows is exact:
        // just inside it nothing passes the travel; just past any end something does.
        let at = |pick: &dyn Fn(&OffsetWindow) -> f64| {
            let mut o = [0.0; 3];
            for w in &f.windows {
                o[component(w.axis).unwrap()] = pick(w);
            }
            o
        };
        let inside = at(&|w| if w.highest - w.lowest > 2.0 { w.lowest + 1.0 } else { (w.lowest + w.highest) / 2.0 });
        assert!(worst_past(&m, &program, inside) <= 0.0, "{inside:?}");
        let inside_hi = at(&|w| if w.highest - w.lowest > 2.0 { w.highest - 1.0 } else { (w.lowest + w.highest) / 2.0 });
        assert!(worst_past(&m, &program, inside_hi) <= 0.0, "{inside_hi:?}");
        for w in &f.windows {
            let k = component(w.axis).unwrap();
            for out in [w.lowest - 1.0, w.highest + 1.0] {
                let mut o = inside;
                o[k] = out;
                assert!(worst_past(&m, &program, o) > 0.5, "{} at {out}: {o:?}", w.axis);
            }
        }
    }

    #[test]
    fn a_tilt_that_no_offset_place_can_reach_leaves_no_window() {
        // 1 m out along the part's X at B90, and a move at the part's zero at B0: no axis
        // travels that far, whichever way the tilt turns the part's X.
        let m = machine(true);
        let dwo = NcMode::Dwo { offset: G54 };
        let mut turn = mv(2, dwo, 0.0, 0.0, 0.0, Some((90.0, 0.0)));
        turn.kind = NcMotionKind::Rapid;
        let f = run(&m, vec![mv(1, work(G54), 0.0, 0.0, 0.0, Some((0.0, 0.0))), turn, mv(3, dwo, 1000.0, 0.0, 0.0, Some((90.0, 0.0)))]);
        assert!(f.windows.iter().any(|w| !w.fits()), "{:?}", f.windows);
    }

    fn g53_z0(line: usize) -> NcMotion {
        let mut up = mv(line, NcMode::Machine, 0.0, 0.0, 0.0, None);
        up.kind = NcMotionKind::Rapid;
        up.target = NcAxes { z: Some(0.0), ..NcAxes::default() };
        up
    }

    /// A work move that writes X and Y but not Z (as the reader leaves Z after G53, G28 or a
    /// tool change, until a Z word).
    fn xy(line: usize, x: f64, y: f64) -> NcMotion {
        let mut m = mv(line, work(G54), x, y, 0.0, None);
        m.target.z = None;
        m
    }

    #[test]
    fn g53_z0_checks_z_alone_and_leaves_x_and_y_to_the_window() {
        // X+100 in G54 (reach 100, past X's top of 0 if it were a machine value), then G53 Z0.
        let f = run(&machine(false), vec![mv(1, work(G54), 100.0, 0.0, 10.0, None), g53_z0(2)]);
        assert!(f.past.is_empty(), "{:?}", f.past);
        assert_eq!(window(&f, G54, 'X').high_line, 1);
        // A G28 home of Z alone is the same.
        let mut home = g53_z0(2);
        home.kind = NcMotionKind::Home { axes: vec!['Z'] };
        let f = run(&machine(false), vec![mv(1, work(G54), 100.0, 0.0, 10.0, None), home]);
        assert!(f.past.is_empty(), "{:?}", f.past);
    }

    #[test]
    fn z_at_home_after_g53_or_a_tool_change_is_not_counted_as_offset_reach() {
        // G54 Z50 with a 100 mm tool reaches 150 on Z; then Z goes home (machine 0) and the
        // program moves in X and Y with no Z word. Z's window stays from line 1 alone: up to
        // 0 − 150, never narrowed by the home Z of 0 counted as reach.
        let want = |f: &PostedFit| {
            let z = window(f, G54, 'Z');
            assert!(near(z, -508.0 - 150.0 + 0.01, -150.01) && (z.low_line, z.high_line) == (1, 1), "{z:?}");
        };
        want(&run(&machine(false), vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), g53_z0(2), xy(3, 10.0, 10.0), xy(4, 20.0, 10.0)]));
        let mut change = g53_z0(2);
        change.kind = NcMotionKind::ToolChange { tool: 2, by_hand: false };
        change.mode = work(G54);
        change.target = NcAxes { x: Some(0.0), y: Some(0.0), z: None, ..NcAxes::default() };
        want(&run(&machine(false), vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), change, xy(3, 10.0, 10.0)]));
        // And a Z word sets it back to offset reach: Z−10 widens the low end.
        let f = run(
            &machine(false),
            vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), g53_z0(2), xy(3, 10.0, 10.0), mv(4, work(G54), 10.0, 10.0, -10.0, None)],
        );
        assert_eq!(window(&f, G54, 'Z').low_line, 4);
    }

    #[test]
    fn a_dogleg_corner_from_home_z_does_not_narrow_the_z_window() {
        // From G53 Z0 a rapid moves X, Y and Z together in G54: its corner, where Z is still on
        // its way down from home, is not counted as G54 reach (every axis stays between the ends).
        let mut down = mv(3, work(G54), 100.0, 20.0, 50.0, None);
        down.kind = NcMotionKind::Rapid;
        let f = run(&machine(false), vec![mv(1, work(G54), 0.0, 0.0, 50.0, None), g53_z0(2), down]);
        let z = window(&f, G54, 'Z');
        assert!(near(z, -508.0 - 150.0 + 0.01, -150.01), "{z:?}");
    }
}
