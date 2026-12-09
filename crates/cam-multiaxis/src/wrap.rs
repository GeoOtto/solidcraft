//! The 4th-axis wrap: a flat 2D toolpath laid around a cylinder coaxial with C, the tool radial,
//! B held and C turning (`cam-plan/Plan - 4th-axis work on the UMCs (2026-12-06).md`, step 5).
//!
//! The flat toolpath is in (s, v, z): `s` the arc length round the face at its radius `r`, `v`
//! along the axis, `z` the height above the face (negative into it), so a point is at radius
//! `ρ = r + z`. It comes from the 2D strategies run with [`flat_tool_radius`] in place of the
//! tool's radius: the wrap owns the side offset, because the walls a radial tool cuts are radial
//! planes, and the tool clears them at every radius only when it is offset in angle by
//! `asin(R_t / ρ_f)` at the floor radius `ρ_f`, not by `R_t / r` (Verify Vera).
//!
//! Under TCPC (Haas G234) the control moves the tip straight in the part between blocks, so a
//! chord between two points at one radius dips into the part by its sagitta. Every flat move is
//! split so that each chord turns at most `2 acos(ρ / (ρ + tolerance))`, and every vertex is
//! placed out from the axis by `1 / cos(δ/2)`: every point of every chord is then at or outside
//! the radius the flat path asks for (`|(1-t)a n_i + t b n_j| >= cos(δ/2) ((1-t)a + t b)`), and
//! no vertex is more than `tolerance` proud. Radially, stock is left, never a gouge.
//!
//! Across the face it is the flat path's own tolerance: a flat arc is split into chords that lie
//! inside it by up to `tolerance` (in s and v), as any arc a control is given as lines is. A
//! pocket wall cut by an arc can stand in by that much, no more.
//!
//! Travel is checked at the vertices, with C solved there. Between two vertices C turns, so the
//! machine's linear axes do not move in straight lines: they can run past a vertex's values by
//! about the chord's sagitta in machine terms. The check is the CAM's estimate; the post's output
//! and the machine simulation make the final call.

use std::f64::consts::TAU;
use std::fmt;

use crate::machine::{Unready, held_rotary};
use solidcraft_cam_kinematics::frame::{add, cross, dot, norm, scale, sub, unit};
use solidcraft_cam_kinematics::{KinematicsError, TableTable};
use solidcraft_cam_model::{Finding, FindingKind, Move, MoveKind, RotaryLock, Toolpath, Vec3};

/// The most chords one wrapped toolpath may become before it is refused.
pub const MAX_WRAPPED_MOVES: usize = 2_000_000;

/// How far from 90° (radians) B may be for the radial wrap; a leaning tool is the plan's step 6.
const RADIAL_B_TOL: f64 = 1e-9;

/// Why a wrap could not be made. Every variant says what to fix.
#[derive(Clone, Debug, PartialEq)]
pub enum WrapError {
    /// A value that is not usable: not finite, a radius or tolerance not above 0, axes that are
    /// not unit and square.
    Invalid(String),
    /// The tool is as wide as the floor is round: no angle keeps it off a radial wall.
    ToolTooWide { tool_radius: f64, floor_radius: f64 },
    /// Something the wrap does not do yet.
    Unsupported(String),
    /// The machine cannot hold the wrap's B, or its C axis is not where the wrap needs it.
    Machine(KinematicsError),
    /// The flat toolpath would wrap into more than [`MAX_WRAPPED_MOVES`] chords.
    TooMuchWork(usize),
    /// The kinematics cannot check the wrap's travel (no tool length, not two rotaries).
    Unready(Unready),
}

impl fmt::Display for WrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WrapError::Invalid(why) | WrapError::Unsupported(why) => write!(f, "{why}"),
            WrapError::ToolTooWide { tool_radius, floor_radius } => write!(
                f,
                "a tool of radius {tool_radius:.3} mm cannot cut a radial wall at a floor radius of {floor_radius:.3} mm: the floor must be rounder than the tool"
            ),
            WrapError::Machine(e) => write!(f, "machine: {e}"),
            WrapError::TooMuchWork(n) => write!(f, "the wrap would make over {n} moves: raise the tolerance"),
            WrapError::Unready(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for WrapError {}

/// The cylinder a flat toolpath is wrapped onto, in the WCS: a point on its axis, the axis (unit,
/// the C axis), the direction where `s = 0` (unit, square to the axis) and the face radius (mm).
/// `s` runs right-handed about `axis`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cylinder {
    pub axis_point: Vec3,
    pub axis: Vec3,
    pub zero: Vec3,
    pub radius: f64,
}

impl Cylinder {
    fn check(&self) -> Result<(), WrapError> {
        let finite = |v: Vec3| v.iter().all(|c| c.is_finite());
        if !(finite(self.axis_point) && finite(self.axis) && finite(self.zero)) {
            return Err(WrapError::Invalid("the cylinder has a coordinate that is not a number".into()));
        }
        if !(self.radius.is_finite() && self.radius > 0.0) {
            return Err(WrapError::Invalid(format!("the face radius {} must be above 0", self.radius)));
        }
        if (norm(self.axis) - 1.0).abs() > 1e-9 || (norm(self.zero) - 1.0).abs() > 1e-9 || dot(self.axis, self.zero).abs() > 1e-9 {
            return Err(WrapError::Invalid("the cylinder's axis and zero direction must be unit and square".into()));
        }
        Ok(())
    }

    /// The outward radial direction at angle `theta` from `zero`, right-handed about `axis`.
    fn radial(&self, theta: f64) -> Vec3 {
        let e1 = cross(self.axis, self.zero);
        add(scale(self.zero, theta.cos()), scale(e1, theta.sin()))
    }
}

/// The radius to run the flat 2D strategy with, in place of the tool's, for a wall cut down to
/// `depth` (mm below the face, positive) on a face of radius `radius`: `r asin(R_t / ρ_f)` with
/// `ρ_f = r - depth`. Run every level of a multi-level path with the deepest level's value: a
/// shallower level then leaves stock, never cuts a wall.
///
/// # Errors
/// [`WrapError::ToolTooWide`] when `R_t >= ρ_f`; [`WrapError::Invalid`] for a value that is not
/// finite, a radius not above 0, a negative tool radius or depth, or a depth through the axis.
pub fn flat_tool_radius(radius: f64, tool_radius: f64, depth: f64) -> Result<f64, WrapError> {
    let floor = floor_radius(radius, tool_radius, depth)?;
    Ok(radius * (tool_radius / floor).asin())
}

/// How far a wall the wrap cuts stands proud of its radial plane at the face, at most (mm): the
/// stock the side offset leaves there, `(r - ρ_f) sin(asin(R_t / ρ_f))`. A strategy names it as
/// a finding when it is over the tolerance.
///
/// # Errors
/// As [`flat_tool_radius`].
pub fn wall_stock(radius: f64, tool_radius: f64, depth: f64) -> Result<f64, WrapError> {
    let floor = floor_radius(radius, tool_radius, depth)?;
    Ok((radius - floor) * (tool_radius / floor))
}

fn floor_radius(radius: f64, tool_radius: f64, depth: f64) -> Result<f64, WrapError> {
    if !(radius.is_finite() && radius > 0.0 && tool_radius.is_finite() && tool_radius >= 0.0 && depth.is_finite() && depth >= 0.0) {
        return Err(WrapError::Invalid(format!("radius {radius}, tool radius {tool_radius} and depth {depth} must be finite, the radius above 0")));
    }
    let floor = radius - depth;
    if floor <= 0.0 {
        return Err(WrapError::Invalid(format!("a depth of {depth} mm goes through the axis of a {radius} mm radius")));
    }
    if tool_radius >= floor {
        return Err(WrapError::ToolTooWide { tool_radius, floor_radius: floor });
    }
    Ok(floor)
}

/// `flat` (its moves in (s, v, z), `work_plane` None) wrapped onto `cylinder` with B held at `b`
/// (radians; 90° for the radial tool) and C turning: one toolpath in the WCS, each move's `axis`
/// radial, `rotary_lock` B. Rapids are wrapped like feeds, so a rapid at clearance stays outside
/// the clearance radius too. Every move's rotaries come from `TableTable::solve_locked`, carried
/// from move to move so C winds on without jumps; each machine axis past its travel gives one
/// `OutOfTravel` finding at its worst move (`nominal` while the pivot is), the move kept.
///
/// # Errors
/// [`WrapError::Invalid`] for a bad cylinder, tolerance or move; [`WrapError::Unsupported`] for a
/// flat toolpath with a work plane, a cycle or engraved text, or a B other than 90°;
/// [`WrapError::Machine`] when the machine cannot hold B at `b` or its C axis is not the
/// cylinder's; [`WrapError::Unready`] for kinematics with no tool length above 0 (the caller
/// sets the operation tool's gauge length with [`TableTable::with_tool_length`]: travel is
/// measured at the gauge line) or without exactly two rotaries; [`WrapError::TooMuchWork`].
pub fn wrap(kinematics: &TableTable, cylinder: &Cylinder, b: f64, flat: &Toolpath, tolerance: f64) -> Result<Toolpath, WrapError> {
    cylinder.check()?;
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(WrapError::Invalid(format!("the tolerance {tolerance} must be above 0")));
    }
    if !b.is_finite() || (b.abs() - std::f64::consts::FRAC_PI_2).abs() > RADIAL_B_TOL {
        return Err(WrapError::Unsupported("the wrap holds the tool radial, at B ±90°; a leaning tool is not made yet".into()));
    }
    if flat.work_plane.is_some() || flat.rotary_lock.is_some() {
        return Err(WrapError::Unsupported("the flat toolpath must be in (s, v, z), with no work plane or held rotary".into()));
    }
    let lock_address = held_rotary(kinematics).map_err(WrapError::Unready)?;
    check_c_axis(kinematics, cylinder)?;
    let mut out = Toolpath {
        operation: flat.operation.clone(),
        tool: flat.tool.clone(),
        spindle_rpm: flat.spindle_rpm,
        coolant: flat.coolant,
        work_plane: None,
        moves: Vec::new(),
        findings: Vec::new(),
        rotary_lock: Some(RotaryLock { address: lock_address, angle: b }),
    };
    let r = cylinder.radius;
    // Flat vertices first, each with the turn of the chord that ends at it; sections in place.
    let mut verts: Vec<Vertex> = Vec::new();
    let mut at: Option<Vec3> = None;
    for (i, m) in flat.moves.iter().enumerate() {
        let bad = |why: &str| WrapError::Invalid(format!("flat move {}: {why}", i + 1));
        if !(m.to.iter().all(|c| c.is_finite())) {
            return Err(bad("a coordinate that is not a number"));
        }
        let pieces: Vec<(Vec3, MoveKind)> = match &m.kind {
            MoveKind::Section { .. } => {
                verts.push(Vertex { p: m.to, kind: m.kind.clone(), feed: m.feed, turn_in: 0.0, axis: m.axis });
                continue;
            }
            MoveKind::Rapid | MoveKind::Linear => vec![(m.to, m.kind.clone())],
            MoveKind::Arc { center, normal, ccw } => {
                let from = at.ok_or_else(|| bad("an arc with no start"))?;
                flat_arc(from, m.to, *center, *normal, *ccw, tolerance).map_err(|why| bad(&why))?.into_iter().map(|p| (p, MoveKind::Linear)).collect()
            }
            MoveKind::Cycle { .. } | MoveKind::TextEngrave { .. } | MoveKind::ProbeMove | MoveKind::Probe { .. } | MoveKind::Manual { .. } => {
                return Err(WrapError::Unsupported("cycles, engraved text, probing and Manual NC entries are not wrapped".into()));
            }
        };
        for (to, kind) in pieces {
            let from = at.unwrap_or(to);
            let (rho0, rho1) = (r + from[2], r + to[2]);
            if !(rho0 > 0.0 && rho1 > 0.0) {
                return Err(bad("a point at or through the cylinder's axis"));
            }
            let turn = (to[0] - from[0]) / r;
            let rho_max = rho0.max(rho1);
            let step_max = 2.0 * (rho_max / (rho_max + tolerance)).acos();
            let n = if turn == 0.0 { 1.0 } else { (turn.abs() / step_max).ceil().max(1.0) };
            if !n.is_finite() || n > MAX_WRAPPED_MOVES as f64 || verts.len() + n as usize > MAX_WRAPPED_MOVES {
                return Err(WrapError::TooMuchWork(MAX_WRAPPED_MOVES));
            }
            let steps = n as usize;
            for k in 1..=steps {
                let p = lerp(from, to, k as f64 / n);
                verts.push(Vertex { p, kind: kind.clone(), feed: m.feed, turn_in: turn.abs() / n, axis: [0.0; 3] });
            }
            at = Some(to);
        }
    }
    // Each vertex is pushed out for the wider of the two chords that meet at it, so both chords
    // stay outside the radius asked for along their whole length.
    let geometric: Vec<usize> = (0..verts.len()).filter(|&i| !matches!(verts[i].kind, MoveKind::Section { .. })).collect();
    for (j, &i) in geometric.iter().enumerate() {
        let next = geometric.get(j + 1).map_or(0.0, |&n| verts[n].turn_in);
        let v = &verts[i];
        let push = 1.0 / (v.turn_in.max(next) / 2.0).cos();
        let radial = cylinder.radial(v.p[0] / r);
        let tip = add(add(cylinder.axis_point, scale(cylinder.axis, v.p[1])), scale(radial, (r + v.p[2]) * push));
        out.moves.push(Move { kind: v.kind.clone(), to: tip, axis: radial, feed: v.feed });
        // Sections that follow this vertex keep their place.
        let upto = geometric.get(j + 1).copied().unwrap_or(verts.len());
        for s in verts.iter().take(upto).skip(i + 1) {
            out.moves.push(Move { kind: s.kind.clone(), to: tip, axis: radial, feed: s.feed });
        }
    }
    // Sections before the first vertex take its tip and axis (their own `to` is flat).
    if let (Some(&first), Some(head)) = (geometric.first(), out.moves.first()) {
        let (to, axis) = (head.to, head.axis);
        let lead: Vec<Move> = verts.iter().take(first).map(|s| Move { kind: s.kind.clone(), to, axis, feed: s.feed }).collect();
        out.moves.splice(0..0, lead);
    } else {
        out.moves.extend(verts.iter().map(|s| Move { kind: s.kind.clone(), to: s.p, axis: s.axis, feed: s.feed }));
    }
    check_travel(kinematics, b, &mut out)?;
    Ok(out)
}

/// The C axis (the direction the tool sees at B = 0 and any C) must be the cylinder's axis.
fn check_c_axis(kinematics: &TableTable, cylinder: &Cylinder) -> Result<(), WrapError> {
    let a0 = kinematics.tool_axis_at(&[0.0, 0.0]).map_err(WrapError::Machine)?;
    let a1 = kinematics.tool_axis_at(&[0.0, 1.0]).map_err(WrapError::Machine)?;
    if norm(sub(a0, a1)) > 1e-9 || norm(cross(a0, cylinder.axis)) > 1e-9 {
        return Err(WrapError::Machine(KinematicsError::InvalidInput(format!(
            "the cylinder's axis {:?} is not the machine's C axis {a0:?} in this WCS",
            cylinder.axis
        ))));
    }
    Ok(())
}

/// Rotaries per move by the held-B solve, carried along; travel checked per move, at the
/// vertices. Between vertices C turns, so under TCPC the linear axes bulge past the chord by about
/// its sagitta (at most the tolerance); the post and the machine simulation make the final call.
fn check_travel(kinematics: &TableTable, b: f64, out: &mut Toolpath) -> Result<(), WrapError> {
    let nominal = kinematics.pivot_is_nominal();
    let mut previous: Option<[f64; 2]> = None;
    let mut worst: std::collections::BTreeMap<char, (f64, Finding)> = std::collections::BTreeMap::new();
    for m in &out.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let angles = kinematics.solve_locked(m.axis, (0, b), previous.as_ref().map(|p| &p[..])).map_err(WrapError::Machine)?;
        let joints = kinematics.joints_at(m.to, &angles).map_err(WrapError::Machine)?;
        for v in kinematics.limit_violations(&joints) {
            let past = v.min.map_or(0.0, |lo| lo - v.value).max(v.max.map_or(0.0, |hi| v.value - hi));
            if worst.get(&v.address).is_none_or(|(w, _)| past > *w) {
                let kind = FindingKind::OutOfTravel { address: v.address, value: v.value, min: v.min, max: v.max, nominal };
                worst.insert(v.address, (past, Finding { at: m.to, kind }));
            }
        }
        previous = Some([angles[0], angles[1]]);
    }
    out.findings.extend(worst.into_values().map(|(_, f)| f));
    Ok(())
}

/// A flat vertex before it is wrapped: the chord that ends at it turns `turn_in` radians.
struct Vertex {
    p: Vec3,
    kind: MoveKind,
    feed: f64,
    turn_in: f64,
    axis: Vec3,
}

fn lerp(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    add(a, scale(sub(b, a), t))
}

/// A flat arc (in the s-v plane, normal along ±z) as chords within `tolerance` of it, ending at
/// `to`. Only arcs in the flat plane are taken.
fn flat_arc(from: Vec3, to: Vec3, center: Vec3, normal: Vec3, ccw: bool, tolerance: f64) -> Result<Vec<Vec3>, String> {
    let n = unit(normal, 1e-12).ok_or("an arc normal with no direction")?;
    if (n[2].abs() - 1.0).abs() > 1e-9 {
        return Err("an arc out of the flat (s, v) plane".into());
    }
    let ccw_up = (n[2] > 0.0) == ccw;
    let (a0, a1) = ((from[1] - center[1]).atan2(from[0] - center[0]), (to[1] - center[1]).atan2(to[0] - center[0]));
    let radius = ((from[0] - center[0]).powi(2) + (from[1] - center[1]).powi(2)).sqrt();
    if !(radius.is_finite() && radius > 0.0) {
        return Err("an arc of no radius".into());
    }
    let mut sweep = a1 - a0;
    if ccw_up {
        if sweep <= 0.0 {
            sweep += TAU;
        }
    } else if sweep >= 0.0 {
        sweep -= TAU;
    }
    let step = if tolerance >= radius { std::f64::consts::PI } else { 2.0 * (1.0 - tolerance / radius).acos() };
    let n = (sweep.abs() / step).ceil().max(1.0);
    if !n.is_finite() || n > MAX_WRAPPED_MOVES as f64 {
        return Err("an arc too fine to split".into());
    }
    let count = n as usize;
    Ok((1..=count)
        .map(|k| {
            if k == count {
                return to;
            }
            let t = k as f64 / n;
            let a = a0 + sweep * t;
            [center[0] + radius * a.cos(), center[1] + radius * a.sin(), from[2] + (to[2] - from[2]) * t]
        })
        .collect())
}
