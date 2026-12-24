//! Step 4 of the machine simulation plan: the machine's own bodies moving along a path of joint
//! values, checked against each other and against the axes' travel.
//!
//! The input is a [`JointSample`] list: the joint values (head axes, then table axes, as the
//! [`Machine`] lists them) at each point of the program, with the NC line and whether the move
//! that arrives there is a rapid. The replay (step 2) makes it from the posted program; this module
//! does not read NC.
//!
//! What is checked, as the plan's table says:
//! - head-side parts (head bodies and the tool, shank and holder at the spindle) against the
//!   table-side bodies and the bodies fixed to the frame (the tool setter among them);
//! - table-side bodies (a swinging trunnion and platter) against the frame bodies;
//! - the job's own bodies ([`WorkBody`]: stock, fixtures, part), which ride the table, against
//!   the head-side parts and the frame bodies. The tool is checked against the fixtures only: its
//!   cutting into the stock is the point, and the part is the gouge check's
//!   (`crate::check_part`).
//!
//! Bodies on the same side are not checked against each other: nested axes touch by design.
//! Each body is checked by its `envelope` primitives, which hold it (plan decision 2: the exact
//! STEP check runs inside them later). A body with no primitives, and every `Enclosure` (a hollow
//! box whose hull would hold the whole machine), is listed in [`MachineCheck::not_checked`] by
//! name and never counted as passed. An `Unassigned` body refuses the whole check by name.
//!
//! A step between two samples is proved clear by the sweep certificate: the certified gap at a
//! point exceeds how far both bodies can move from there plus the margin
//! ([`super::pair::chain_displacement`]). A feed, and a rapid under [`RapidMode::Linear`], runs
//! straight in the joints. A rapid under [`RapidMode::PerAxis`] may lead with any axis, so the whole
//! box of joint values between its ends is proved clear, split where the certificate fails, unless
//! the sample says its rapid runs straight ([`JointSample::straight`]: the replay worked out where
//! each axis arrives). A step that cannot be proved within the budget is reported as a contact
//! (`resolved: false`), the safe side. Nothing is swept into a sample that starts a run
//! ([`JointSample::starts_run`]): the machine moved there by a way not known.

use solidcraft_cam_model::{AxisKind, BodyMount, BodyRole, BodyShape, Machine, Primitive, RapidMode, Vec3};
use thiserror::Error;

use super::pair::{ChainAxis, Convex, PairError, Placed, certify_sweep, chain_displacement, cutter_convexes, gap_between};
use crate::cutter::Cutter;
use crate::kinematics::{KinematicsError, MachineKinematics, RigidPose};

/// Why the machine could not be checked at all.
#[derive(Clone, Debug, Error, PartialEq)]
pub enum SceneError {
    /// A body that is not assigned to the frame or an axis: checking it as fixed could miss the
    /// collisions of a part that moves.
    #[error("machine bodies not checked: {0} not assigned")]
    Unassigned(String),
    /// The machine, a joint sample or an option cannot be used.
    #[error("{0}")]
    Bad(String),
    #[error(transparent)]
    Pair(#[from] PairError),
    #[error(transparent)]
    Kinematics(#[from] KinematicsError),
    /// The caller asked to stop.
    #[error("cancelled")]
    Cancelled,
}

/// The joint values at one point of the program.
#[derive(Clone, Debug, PartialEq)]
pub struct JointSample {
    /// Head axes then table axes, as the machine lists them; mm and radians.
    pub joints: Vec<f64>,
    /// The NC line this point belongs to (an index into the posted program).
    pub line: usize,
    /// Whether the move that arrives at this point is a rapid (G00).
    pub rapid: bool,
    /// For a rapid: the joints run straight to here all the same (the replay put a sample where
    /// each axis of a per-axis rapid arrives), so it is checked as a straight step.
    pub straight: bool,
    /// The first sample of a run: the machine made moves before it that were not checked, so
    /// nothing is swept from the sample before it to this one.
    pub starts_run: bool,
}

/// The tool in the spindle: its shape, and its length from the tip to the spindle gauge line (mm,
/// nominal from the tool record until measured lengths are read, plan call 3).
#[derive(Clone, Debug)]
pub struct SpindleTool<'a> {
    pub cutter: &'a Cutter,
    pub length: f64,
}

/// What one of the job's bodies is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Stock,
    Fixture,
    Part,
}

/// One of the job's bodies on the machine: the stock, a fixture or the part, as primitives that
/// hold it, in machine coordinates with every joint at zero (the frame the work offsets are
/// given in: on a Haas, a point at `O + w` for offset `O` and program point `w`, probed with the
/// table at B0 C0). It rides the table axis nearest the part (the last one the machine lists),
/// or the frame on a machine whose table does not move.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkBody {
    pub name: String,
    pub kind: WorkKind,
    pub shapes: Vec<Primitive>,
}

/// How hard to look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneOptions {
    /// Bodies closer than this (mm) are reported.
    pub margin: f64,
    /// The gap bound's tolerance (mm).
    pub tolerance: f64,
    /// Steps are not split below this fraction of a move.
    pub min_dt: f64,
    /// Gap evaluations allowed per pair per move.
    pub budget: usize,
}

impl Default for SceneOptions {
    fn default() -> Self {
        SceneOptions { margin: 1.0, tolerance: 0.01, min_dt: 1e-4, budget: 400 }
    }
}

/// Something the check found.
#[derive(Clone, Debug, PartialEq)]
pub enum MachineFinding {
    /// An axis past its travel at a sample.
    OutOfTravel { axis: char, value: f64, line: usize },
    /// An axis within its `near_limit` band of a limit (once each time it enters the band).
    NearLimit { axis: char, value: f64, limit: f64, line: usize },
    /// Two bodies come within the margin on the move arriving at `line`: `t` is where along it (0 to
    /// 1; for a per-axis rapid, where the first box that could not be proved starts), `gap` the
    /// certified gap there, `resolved` false when the budget or resolution ran out first.
    Collision { a: String, b: String, line: usize, t: f64, gap: f64, resolved: bool },
}

/// The result: findings in program order, and the bodies that were not checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MachineCheck {
    pub findings: Vec<MachineFinding>,
    /// "<id> (<name>): <why>", for each body not checked. Never empty silently: a machine with
    /// none checked says so here.
    pub not_checked: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Head,
    Table,
    Frame,
}

/// A checked body: its primitives at zero joints, the axis whose pose places it, and the axes
/// that carry it (machine base first).
struct Part {
    name: String,
    side: Side,
    axis: Option<usize>,
    shapes: Vec<Convex>,
    spheres: Vec<(Vec3, f64)>,
    chain: Vec<usize>,
    /// The tool in the spindle (not checked against the stock or the part).
    tool: bool,
    work: Option<WorkKind>,
}

fn axes(m: &Machine) -> Vec<&solidcraft_cam_model::Axis> {
    m.head_axes.iter().chain(m.table_axes.iter()).collect()
}

/// The parts to check, and the bodies left out with why.
fn parts(m: &Machine, tool: Option<&SpindleTool>, work: &[WorkBody]) -> Result<(Vec<Part>, Vec<String>), SceneError> {
    let all = axes(m);
    let heads = m.head_axes.len();
    // The tool is placed at the gauge line along machine Z by the head Z's pose; a head that tilts
    // would need the tool's pose to follow the head chain, which is not written yet.
    if let Some(a) = m.head_axes.iter().find(|a| a.kind == AxisKind::Rotary) {
        return Err(SceneError::Bad(format!("machine {}: a rotary head axis ({}) is not checked yet", m.name, a.address)));
    }
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for b in &m.models {
        let (side, axis) = match b.on {
            BodyMount::Unassigned => return Err(SceneError::Unassigned(b.id.clone())),
            BodyMount::Frame => (Side::Frame, None),
            BodyMount::Axis { address } => {
                let i = all
                    .iter()
                    .position(|a| a.address == address)
                    .ok_or_else(|| SceneError::Bad(format!("body {} is on axis {address}, which the machine does not have", b.id)))?;
                (if i < heads { Side::Head } else { Side::Table }, Some(i))
            }
        };
        if b.role == BodyRole::Enclosure {
            skipped.push(format!("{} ({}): an enclosure is hollow; its walls are not checked yet", b.id, b.name));
            continue;
        }
        let prims = match &b.shape {
            BodyShape::Primitives { shapes } if !shapes.is_empty() => shapes.as_slice(),
            _ => b.envelope.as_slice(),
        };
        if prims.is_empty() {
            skipped.push(format!("{} ({}): no primitives hold it yet", b.id, b.name));
            continue;
        }
        let shapes = prims.iter().map(Convex::from_primitive).collect::<Result<Vec<_>, _>>()?;
        let spheres = shapes.iter().map(Convex::bounding).collect();
        out.push(Part { name: b.name.clone(), side, axis, shapes, spheres, chain: chain_of(side, axis, heads, all.len()), tool: false, work: None });
    }
    // The job's bodies ride the last table axis, or the frame.
    let (side, axis) = if m.table_axes.is_empty() { (Side::Frame, None) } else { (Side::Table, Some(all.len() - 1)) };
    for w in work {
        if w.shapes.is_empty() {
            skipped.push(format!("{}: no shape given for it", w.name));
            continue;
        }
        let shapes = w.shapes.iter().map(Convex::from_primitive).collect::<Result<Vec<_>, _>>()?;
        let spheres = shapes.iter().map(Convex::bounding).collect();
        let chain = chain_of(side, axis, heads, all.len());
        out.push(Part { name: w.name.clone(), side, axis, shapes, spheres, chain, tool: false, work: Some(w.kind) });
    }
    match tool {
        None => skipped.push("tool: no tool in the spindle given".to_owned()),
        Some(t) => match m.head_axes.iter().position(|a| a.address == 'Z') {
            None => skipped.push("tool: the machine has no head Z axis to carry the spindle".to_owned()),
            Some(z) => {
                if !(t.length.is_finite() && t.length > 0.0) {
                    return Err(SceneError::Bad(format!("a tool length of {} mm", t.length)));
                }
                let g = m.spindle_gauge;
                let tip = [g[0], g[1], g[2] - t.length];
                let shapes: Vec<Convex> = cutter_convexes(t.cutter, tip, [0.0, 0.0, 1.0])?.into_iter().map(|p| p.shape).collect();
                let spheres = shapes.iter().map(Convex::bounding).collect();
                out.push(Part {
                    name: "tool".to_owned(),
                    side: Side::Head,
                    axis: Some(z),
                    shapes,
                    spheres,
                    chain: (0..heads).rev().collect(),
                    tool: true,
                    work: None,
                });
            }
        },
    }
    Ok((out, skipped))
}

/// The axes that carry a body, machine base first. Head axes are listed from the spindle back to
/// the frame (as `body_transforms` places them), so a head body on axis `i` is carried by `i` and
/// every head axis after it; table axes are listed base first, so a table body on axis `i` is
/// carried by every table axis up to and including it. Taking more than the true chain only adds
/// displacement (the safe side).
fn chain_of(side: Side, axis: Option<usize>, heads: usize, total: usize) -> Vec<usize> {
    match (side, axis) {
        (Side::Head, Some(i)) => (i..heads).rev().collect(),
        (Side::Table, Some(i)) => (heads..=i.min(total.saturating_sub(1))).collect(),
        _ => Vec::new(),
    }
}

fn placed(p: &Part, poses: &[RigidPose]) -> Vec<Placed> {
    let pose = p.axis.and_then(|i| poses.get(i)).copied().unwrap_or(RigidPose::IDENTITY);
    p.shapes.iter().map(|s| Placed { shape: *s, pose }).collect()
}

/// How far part `p` can move while each joint runs anywhere between `from` and `to`.
fn displacement(m: &[&solidcraft_cam_model::Axis], p: &Part, from: &[f64], to: &[f64]) -> Result<f64, PairError> {
    let chain: Vec<ChainAxis> = p
        .chain
        .iter()
        .filter_map(|&i| {
            let a = m.get(i)?;
            let (s, e) = (*from.get(i)?, *to.get(i)?);
            Some(match a.kind {
                AxisKind::Linear => ChainAxis::Linear { direction: a.direction, start: s, end: e },
                AxisKind::Rotary => ChainAxis::Rotary { pivot: a.pivot, direction: a.direction, start: s, end: e },
            })
        })
        .collect();
    chain_displacement(&p.spheres, &chain)
}

/// Checks the machine's bodies along `path`. `cancel` is asked between moves.
///
/// # Errors
/// [`SceneError::Unassigned`] for a body assigned to nothing; [`SceneError::Bad`] for samples
/// with the wrong number of joints or values that are not numbers; [`SceneError::Cancelled`].
pub fn check_path(
    machine: &Machine,
    kinematics: &dyn MachineKinematics,
    path: &[JointSample],
    tool: Option<&SpindleTool>,
    options: SceneOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<MachineCheck, SceneError> {
    check_path_with(machine, kinematics, path, tool, &[], options, cancel)
}

/// [`check_path`] with the job's own bodies on the table (`work`).
///
/// # Errors
/// As [`check_path`]; a work body whose primitive cannot be used is [`SceneError::Pair`].
pub fn check_path_with(
    machine: &Machine,
    kinematics: &dyn MachineKinematics,
    path: &[JointSample],
    tool: Option<&SpindleTool>,
    work: &[WorkBody],
    options: SceneOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<MachineCheck, SceneError> {
    check_inner(machine, kinematics, path, tool, work, options, false, cancel)
}

/// Only the tool's own pairs along `path` (no travel, no body-to-body pairs): for checking each
/// tool over the stretch of program it is in the spindle, beside one whole check with none.
pub(crate) fn check_tool_steps(
    machine: &Machine,
    kinematics: &dyn MachineKinematics,
    path: &[JointSample],
    tool: &SpindleTool,
    work: &[WorkBody],
    options: SceneOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<MachineCheck, SceneError> {
    check_inner(machine, kinematics, path, Some(tool), work, options, true, cancel)
}

#[allow(clippy::too_many_arguments)]
fn check_inner(
    machine: &Machine,
    kinematics: &dyn MachineKinematics,
    path: &[JointSample],
    tool: Option<&SpindleTool>,
    work: &[WorkBody],
    options: SceneOptions,
    tool_only: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<MachineCheck, SceneError> {
    let ax = axes(machine);
    let n = ax.len();
    if let Some(s) = path.iter().find(|s| s.joints.len() != n || s.joints.iter().any(|v| !v.is_finite())) {
        return Err(SceneError::Bad(format!(
            "line {}: {} joint values for a machine with {n} axes, or a value that is not a number",
            s.line,
            s.joints.len()
        )));
    }
    if !(options.margin.is_finite() && options.margin >= 0.0 && options.tolerance.is_finite() && options.tolerance > 0.0) {
        return Err(SceneError::Bad("a margin or tolerance that is not usable".to_owned()));
    }
    let (parts, not_checked) = parts(machine, tool, work)?;
    let mut out = MachineCheck { findings: Vec::new(), not_checked };
    if !tool_only {
        travel(&ax, path, &mut out.findings);
    }
    let pairs: Vec<(usize, usize)> = (0..parts.len())
        .flat_map(|i| (0..parts.len()).map(move |j| (i, j)))
        .filter(|&(i, j)| {
            let (a, b) = (&parts[i], &parts[j]);
            if tool_only && !a.tool {
                return false;
            }
            // The tool cuts the stock by design, and the part is the gouge check's.
            if a.tool && matches!(b.work, Some(WorkKind::Stock | WorkKind::Part)) {
                return false;
            }
            (a.side == Side::Head && b.side != Side::Head) || (a.side == Side::Table && b.side == Side::Frame)
        })
        .collect();
    for w in path.windows(2) {
        if cancel() {
            return Err(SceneError::Cancelled);
        }
        let [from, to] = w else { continue };
        if to.starts_run {
            continue;
        }
        let per_axis = to.rapid && !to.straight && machine.rapid == RapidMode::PerAxis;
        for &(i, j) in &pairs {
            let (a, b) = (&parts[i], &parts[j]);
            let found = if per_axis {
                box_clear(kinematics, &ax, a, b, &from.joints, &to.joints, options)?
            } else {
                line_clear(kinematics, &ax, a, b, &from.joints, &to.joints, options)?
            };
            if let Some((t, gap, resolved)) = found {
                out.findings.push(MachineFinding::Collision { a: a.name.clone(), b: b.name.clone(), line: to.line, t, gap, resolved });
            }
        }
    }
    Ok(out)
}

fn gap_at(k: &dyn MachineKinematics, a: &Part, b: &Part, joints: &[f64], o: SceneOptions) -> Result<f64, SceneError> {
    let poses = k.body_transforms(joints)?;
    Ok(gap_between(&placed(a, &poses), &placed(b, &poses), o.tolerance, o.budget))
}

fn lerp(a: &[f64], b: &[f64], t: f64) -> Vec<f64> {
    a.iter().zip(b).map(|(x, y)| x + (y - x) * t).collect()
}

/// A move straight in the joints: `None` when proved clear, else where it was not.
fn line_clear(
    k: &dyn MachineKinematics,
    ax: &[&solidcraft_cam_model::Axis],
    a: &Part,
    b: &Part,
    from: &[f64],
    to: &[f64],
    o: SceneOptions,
) -> Result<Option<(f64, f64, bool)>, SceneError> {
    let mut failed: Option<SceneError> = None;
    let outcome = certify_sweep(
        |t| match gap_at(k, a, b, &lerp(from, to, t), o) {
            Ok(g) => Ok(g),
            Err(e) => {
                let msg = e.to_string();
                failed = Some(e);
                Err(PairError::Sweep(msg))
            }
        },
        |t0, t1| {
            let (p, q) = (lerp(from, to, t0), lerp(from, to, t1));
            Ok(displacement(ax, a, &p, &q)? + displacement(ax, b, &p, &q)?)
        },
        o.margin,
        o.min_dt,
        o.budget,
    );
    let outcome = match (outcome, failed) {
        (_, Some(e)) => return Err(e),
        (r, None) => r?,
    };
    Ok(match outcome {
        super::pair::SweepOutcome::Clear { .. } => None,
        super::pair::SweepOutcome::Contact { t, lower, resolved, .. } => Some((t, lower, resolved)),
    })
}

/// A per-axis rapid: every joint anywhere between its two ends, in any order. The box of joint
/// values is proved clear from its centre (the gap there exceeds how far both bodies can move to any
/// corner, plus the margin), split across its widest axis where that fails. `None` when proved
/// clear; else the first box not proved, as a fraction of the way along the move's diagonal.
fn box_clear(
    k: &dyn MachineKinematics,
    ax: &[&solidcraft_cam_model::Axis],
    a: &Part,
    b: &Part,
    from: &[f64],
    to: &[f64],
    o: SceneOptions,
) -> Result<Option<(f64, f64, bool)>, SceneError> {
    let lo: Vec<f64> = from.iter().zip(to).map(|(x, y)| x.min(*y)).collect();
    let hi: Vec<f64> = from.iter().zip(to).map(|(x, y)| x.max(*y)).collect();
    // Rotary widths count by a nominal 500 mm lever so a long linear axis and a big turn compare.
    let weight = |i: usize| if ax.get(i).is_some_and(|a| a.kind == AxisKind::Rotary) { 500.0 } else { 1.0 };
    let full: f64 = (0..lo.len()).map(|i| (hi[i] - lo[i]) * weight(i)).fold(0.0, f64::max);
    let mut open = vec![(lo, hi)];
    let mut evaluations = 0;
    while let Some((l, h)) = open.pop() {
        let c: Vec<f64> = l.iter().zip(&h).map(|(x, y)| 0.5 * (x + y)).collect();
        let g = gap_at(k, a, b, &c, o)?;
        evaluations += 1;
        let d = displacement(ax, a, &c, &h)? + displacement(ax, b, &c, &h)?;
        if g > d + o.margin {
            continue;
        }
        let (widest, size) = (0..l.len()).map(|i| (i, (h[i] - l[i]) * weight(i))).fold((0, 0.0), |m, x| if x.1 > m.1 { x } else { m });
        let along = |v: &[f64]| {
            let span: f64 = (0..v.len().min(from.len()).min(to.len()))
                .map(|i| (to.get(i).copied().unwrap_or(0.0) - from.get(i).copied().unwrap_or(0.0)).abs())
                .sum();
            let here: f64 = (0..v.len().min(from.len()).min(to.len()))
                .map(|i| (v.get(i).copied().unwrap_or(0.0) - from.get(i).copied().unwrap_or(0.0)).abs())
                .sum();
            if span > 0.0 { (here / span).clamp(0.0, 1.0) } else { 0.0 }
        };
        if g <= o.margin {
            return Ok(Some((along(&c), g, true)));
        }
        if size <= o.min_dt * full.max(1e-9) || evaluations >= o.budget {
            return Ok(Some((along(&c), g - d, false)));
        }
        let mid = 0.5 * (l[widest] + h[widest]);
        let (mut h1, mut l2) = (h.clone(), l.clone());
        h1[widest] = mid;
        l2[widest] = mid;
        open.push((l2, h));
        open.push((l, h1));
    }
    Ok(None)
}

/// Travel: each joint against its limits at every sample (joints run monotonically between
/// samples, so a limit crossed inside a move is crossed at a sample), and the near-limit band.
fn travel(ax: &[&solidcraft_cam_model::Axis], path: &[JointSample], out: &mut Vec<MachineFinding>) {
    let mut near = vec![false; ax.len()];
    for s in path {
        for (i, a) in ax.iter().enumerate() {
            let Some(&v) = s.joints.get(i) else { continue };
            let (min, max) = (a.limits.min, a.limits.max);
            if min.is_some_and(|m| v < m) || max.is_some_and(|m| v > m) {
                out.push(MachineFinding::OutOfTravel { axis: a.address, value: v, line: s.line });
                continue;
            }
            let band = a.near_limit.filter(|b| b.is_finite() && *b > 0.0);
            let close = band.and_then(|b| [min, max].into_iter().flatten().find(|m| (v - m).abs() <= b));
            match (close, near.get_mut(i)) {
                (Some(limit), Some(flag)) if !*flag => {
                    *flag = true;
                    out.push(MachineFinding::NearLimit { axis: a.address, value: v, limit, line: s.line });
                }
                (None, Some(flag)) => *flag = false,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{Axis, MachineBody, Primitive, RotaryLimits, ToolKind};

    use super::*;

    /// Head Z carries the head; table X carries the table. The test machine's own kinematics:
    /// Z lifts the head by j0, X moves the table by j1 along +X.
    struct Kin;
    impl MachineKinematics for Kin {
        fn joints(&self, _: [f64; 3], _: [f64; 3], _: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
            Err(KinematicsError::Unreachable("not used".into()))
        }
        fn body_transforms(&self, j: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
            let z = RigidPose { origin: [0.0, 0.0, j[0]], ..RigidPose::IDENTITY };
            let x = RigidPose { origin: [j[1], 0.0, 0.0], ..RigidPose::IDENTITY };
            Ok(vec![z, x])
        }
    }

    fn body(id: &str, on: BodyMount, role: BodyRole, min: Vec3, max: Vec3) -> MachineBody {
        MachineBody {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            on,
            role,
            shape: BodyShape::Primitives { shapes: vec![Primitive::Box { min, max }] },
            envelope: Vec::new(),
        }
    }

    /// The head's nose is at z 100 over a 400 × 200 table whose top is z 0. A tool setter sits
    /// beside the table (y 150..170), out of reach of the table and the head.
    fn machine(rapid: RapidMode) -> Machine {
        let lin = |address, direction: Vec3, min, max, near| Axis {
            address,
            kind: AxisKind::Linear,
            direction,
            pivot: [0.0; 3],
            limits: RotaryLimits { min: Some(min), max: Some(max) },
            model: None,
            near_limit: near,
        };
        Machine {
            id: "m".into(),
            name: "test".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0], -300.0, 0.0, Some(10.0))],
            table_axes: vec![lin('X', [1.0, 0.0, 0.0], -400.0, 400.0, None)],
            max_spindle_rpm: 12000.0,
            max_feed: 10000.0,
            rapid_feed: 20000.0,
            tool_change_position: None,
            tcpc: false,
            dynamic_work_offset: false,
            models: vec![
                body("head", BodyMount::Axis { address: 'Z' }, BodyRole::Head, [-50.0, -50.0, 100.0], [50.0, 50.0, 300.0]),
                body("table", BodyMount::Axis { address: 'X' }, BodyRole::Table, [-200.0, -100.0, -50.0], [200.0, 100.0, 0.0]),
                body("setter", BodyMount::Frame, BodyRole::ToolSetter, [300.0, 150.0, 0.0], [320.0, 170.0, 60.0]),
            ],
            rapid,
            spindle_gauge: [0.0, 0.0, 100.0],
            pivot_measured: true,
            post_defaults: solidcraft_cam_model::PostOptions::default(),
            home_centre: None,
            proshop_resources: Vec::new(),
            tool_library: None,
            table: None,
            tool_setter: None,
            timing: Default::default(),
        }
    }

    fn at(z: f64, x: f64, line: usize, rapid: bool) -> JointSample {
        JointSample { joints: vec![z, x], line, rapid, straight: false, starts_run: false }
    }

    fn run(m: &Machine, path: &[JointSample], tool: Option<&SpindleTool>) -> MachineCheck {
        check_path(m, &Kin, path, tool, SceneOptions::default(), &|| false).unwrap()
    }

    fn hits(c: &MachineCheck) -> Vec<(String, String, usize)> {
        c.findings
            .iter()
            .filter_map(|f| match f {
                MachineFinding::Collision { a, b, line, .. } => Some((a.clone(), b.clone(), *line)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_head_coming_down_onto_the_table_is_found_and_stopping_short_is_clear() {
        let m = machine(RapidMode::PerAxis);
        // 2 mm above the table at the bottom: clear of the 1 mm margin.
        assert!(hits(&run(&m, &[at(0.0, 0.0, 1, false), at(-98.0, 0.0, 2, false)], None)).is_empty());
        // 0.5 mm above: within the margin, on line 2.
        let c = run(&m, &[at(0.0, 0.0, 1, false), at(-99.5, 0.0, 2, false)], None);
        assert_eq!(hits(&c), vec![("head".to_owned(), "table".to_owned(), 2)]);
        // Z at 0 is at its top limit, inside its near band: that is reported too.
        assert!(c.findings.contains(&MachineFinding::NearLimit { axis: 'Z', value: 0.0, limit: 0.0, line: 1 }));
        // The gap reaches the margin at t = 99 / 99.5.
        let Some(MachineFinding::Collision { t, gap, .. }) = c.findings.iter().find(|f| matches!(f, MachineFinding::Collision { .. })) else {
            panic!("{:?}", c.findings)
        };
        assert!(*t > 0.99 && *t <= 99.0 / 99.5 + 1e-9 && *gap <= 1.0, "{t} {gap}");
    }

    #[test]
    fn nothing_is_swept_into_a_sample_that_starts_a_run_and_a_straight_rapid_is_one_line() {
        let m = machine(RapidMode::PerAxis);
        // The head comes down onto the table between the two samples; with the second starting a
        // run (moves not known in between), that step is not swept and not reported.
        let mut to = at(-99.5, 0.0, 2, false);
        assert_eq!(hits(&run(&m, &[at(0.0, 0.0, 1, false), to.clone()], None)).len(), 1);
        to.starts_run = true;
        assert!(hits(&run(&m, &[at(0.0, 0.0, 1, false), to], None)).is_empty());
    }

    #[test]
    fn a_per_axis_rapid_is_checked_for_every_order_the_axes_could_run_in() {
        // Z to −105 and X to +300. Straight in the joints the head's bottom passes z 0 only once
        // the table has moved past x 285, 35 mm clear of the head; with Z first, the head goes
        // 5 mm into the table before it moves.
        let path = [at(0.0, 0.0, 1, true), at(-105.0, 300.0, 2, true)];
        assert!(hits(&run(&machine(RapidMode::Linear), &path, None)).is_empty());
        assert_eq!(hits(&run(&machine(RapidMode::PerAxis), &path, None)), vec![("head".to_owned(), "table".to_owned(), 2)]);
        // A feed always runs straight, whatever the rapid mode.
        let feed = [at(0.0, 0.0, 1, false), at(-105.0, 300.0, 2, false)];
        assert!(hits(&run(&machine(RapidMode::PerAxis), &feed, None)).is_empty());
    }

    #[test]
    fn the_tool_in_the_spindle_is_checked_with_the_head() {
        let m = machine(RapidMode::PerAxis);
        let cutter = Cutter::from_tool(&crate::tests::tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 40.0, 10.0)).unwrap();
        // 50 mm from the gauge line (z 100) to the tip: the tip is at z 50 with all axes at zero.
        let tool = SpindleTool { cutter: &cutter, length: 50.0 };
        assert!(hits(&run(&m, &[at(0.0, 0.0, 1, false), at(-45.0, 0.0, 2, false)], Some(&tool))).is_empty());
        let c = run(&m, &[at(0.0, 0.0, 1, false), at(-49.5, 0.0, 2, false)], Some(&tool));
        assert_eq!(hits(&c), vec![("tool".to_owned(), "table".to_owned(), 2)]);
        // Without a tool, the check says the tool was not checked.
        assert!(run(&m, &[at(0.0, 0.0, 1, false)], None).not_checked.iter().any(|s| s.starts_with("tool")));
    }

    /// Head axes are listed from the spindle back: Z rides on X. The head body is on Z, so an
    /// X-only move carries it too.
    struct HeadOnX;
    impl MachineKinematics for HeadOnX {
        fn joints(&self, _: [f64; 3], _: [f64; 3], _: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
            Err(KinematicsError::Unreachable("not used".into()))
        }
        fn body_transforms(&self, j: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
            let z = RigidPose { origin: [j[1], 0.0, j[0]], ..RigidPose::IDENTITY };
            let x = RigidPose { origin: [j[1], 0.0, 0.0], ..RigidPose::IDENTITY };
            Ok(vec![z, x])
        }
    }

    #[test]
    fn a_head_body_on_z_is_carried_by_the_head_axes_behind_it() {
        // Head axes [Z, X], no table axes. A post fixed to the frame stands 100 mm to the +X side
        // of the head (head x −50..50, post x 150..170). An X-only move of +120 puts the head 20 mm
        // into it; only Z's own travel counted (no displacement for X) would prove it clear.
        let mut m = machine(RapidMode::PerAxis);
        let x = m.table_axes.remove(0);
        m.head_axes.push(x);
        m.models = vec![
            body("head", BodyMount::Axis { address: 'Z' }, BodyRole::Head, [-50.0, -50.0, 100.0], [50.0, 50.0, 300.0]),
            body("post", BodyMount::Frame, BodyRole::Other, [150.0, -20.0, 0.0], [170.0, 20.0, 200.0]),
        ];
        for rapid in [false, true] {
            let path = [at(-10.0, 0.0, 1, rapid), at(-10.0, 120.0, 2, rapid)];
            let c = check_path(&m, &HeadOnX, &path, None, SceneOptions::default(), &|| false).unwrap();
            assert_eq!(hits(&c), vec![("head".to_owned(), "post".to_owned(), 2)], "rapid {rapid}");
            // Stopping 2 mm short is clear.
            let short = [at(-10.0, 0.0, 1, rapid), at(-10.0, 98.0, 2, rapid)];
            assert!(hits(&check_path(&m, &HeadOnX, &short, None, SceneOptions::default(), &|| false).unwrap()).is_empty());
        }
        // A rotary head axis is refused by name until the tool follows the head chain.
        m.head_axes[1].kind = AxisKind::Rotary;
        let e = check_path(&m, &HeadOnX, &[at(0.0, 0.0, 1, false)], None, SceneOptions::default(), &|| false).unwrap_err();
        assert!(e.to_string().contains("rotary head axis (X)"), "{e}");
    }

    fn work(name: &str, kind: WorkKind, min: Vec3, max: Vec3) -> WorkBody {
        WorkBody { name: name.into(), kind, shapes: vec![Primitive::Box { min, max }] }
    }

    #[test]
    fn the_jobs_stock_fixture_and_part_ride_the_table_and_are_checked() {
        // On the table (top z 0, moving with X): stock x −40..40 up to z 30, the part inside it up
        // to z 25, a vise jaw x 60..100 up to z 40. The tool's tip is 50 mm under the gauge line
        // (z 100), the head's bottom at the gauge line.
        let m = machine(RapidMode::Linear);
        let jobs = [
            work("stock", WorkKind::Stock, [-40.0, -20.0, 0.0], [40.0, 20.0, 30.0]),
            work("part", WorkKind::Part, [-30.0, -15.0, 0.0], [30.0, 15.0, 25.0]),
            work("vise jaw", WorkKind::Fixture, [60.0, -50.0, 0.0], [100.0, 50.0, 40.0]),
        ];
        let cutter = Cutter::from_tool(&crate::tests::tool(ToolKind::FlatEndMill, 10.0, 0.0, 20.0, 40.0, 10.0)).unwrap();
        let tool = SpindleTool { cutter: &cutter, length: 50.0 };
        let go = |path: &[JointSample], t: Option<&SpindleTool>| {
            hits(&check_path_with(&m, &Kin, path, t, &jobs, SceneOptions::default(), &|| false).unwrap())
        };
        // Z−25: the tip at z 25 is down in the stock and on the part's top: cutting, not a
        // collision. The head's bottom (z 75) is 45 over the stock.
        assert!(go(&[at(0.0, 0.0, 1, false), at(-25.0, 0.0, 2, false)], Some(&tool)).is_empty());
        // Then X−80 brings the jaw (x −20..20, top 40) under the tip: the tool hits the jaw.
        let path = [at(0.0, 0.0, 1, false), at(-25.0, 0.0, 2, false), at(-25.0, -80.0, 3, false)];
        assert_eq!(go(&path, Some(&tool)), vec![("tool".to_owned(), "vise jaw".to_owned(), 3)]);
        // With no tool, the head's bottom to 30.5 over x 0: 0.5 mm over the stock (hit), 5.5 over
        // the part (clear).
        assert_eq!(go(&[at(0.0, 0.0, 1, false), at(-69.5, 0.0, 2, false)], None), vec![("head".to_owned(), "stock".to_owned(), 2)]);
        // A tool setter fixed beside the table, above its top (z 5..60): the table passes under it,
        // the jaw riding on it does not.
        let mut m2 = m.clone();
        m2.models[2] = body("setter", BodyMount::Frame, BodyRole::ToolSetter, [140.0, -20.0, 5.0], [160.0, 20.0, 60.0]);
        let c =
            check_path_with(&m2, &Kin, &[at(0.0, 0.0, 1, false), at(0.0, 50.0, 2, false)], None, &jobs, SceneOptions::default(), &|| false).unwrap();
        assert_eq!(hits(&c), vec![("vise jaw".to_owned(), "setter".to_owned(), 2)]);
        // A job body with no shape is named, never passed.
        let c = check_path_with(
            &m,
            &Kin,
            &[at(0.0, 0.0, 1, false)],
            None,
            &[WorkBody { name: "clamp".into(), kind: WorkKind::Fixture, shapes: Vec::new() }],
            SceneOptions::default(),
            &|| false,
        )
        .unwrap();
        assert!(c.not_checked.iter().any(|s| s.starts_with("clamp:")), "{:?}", c.not_checked);
    }

    #[test]
    fn the_table_swinging_into_a_frame_body_is_found() {
        // At X +100 the table's end reaches x 300, the setter's side, but the setter is beside it
        // in Y; move the setter over the table's path and it is hit.
        let mut m = machine(RapidMode::Linear);
        assert!(hits(&run(&m, &[at(0.0, 0.0, 1, false), at(0.0, 150.0, 2, false)], None)).is_empty());
        m.models[2] = body("setter", BodyMount::Frame, BodyRole::ToolSetter, [340.0, -20.0, -20.0], [360.0, 20.0, 60.0]);
        let c = run(&m, &[at(0.0, 0.0, 1, false), at(0.0, 150.0, 2, false)], None);
        assert_eq!(hits(&c), vec![("table".to_owned(), "setter".to_owned(), 2)]);
    }

    #[test]
    fn travel_past_a_limit_and_into_the_near_band_are_reported_once_each() {
        let m = machine(RapidMode::Linear);
        let c = run(
            &m,
            &[at(-100.0, 0.0, 1, false), at(-292.0, 0.0, 2, false), at(-295.0, 0.0, 3, false), at(-305.0, 0.0, 4, false), at(-100.0, 0.0, 5, false)],
            None,
        );
        let travel: Vec<&MachineFinding> = c.findings.iter().filter(|f| !matches!(f, MachineFinding::Collision { .. })).collect();
        assert_eq!(
            travel,
            vec![
                &MachineFinding::NearLimit { axis: 'Z', value: -292.0, limit: -300.0, line: 2 },
                &MachineFinding::OutOfTravel { axis: 'Z', value: -305.0, line: 4 },
            ]
        );
    }

    #[test]
    fn bodies_not_checked_are_named_and_an_unassigned_body_refuses() {
        let mut m = machine(RapidMode::PerAxis);
        let mut enclosure = body("cab", BodyMount::Frame, BodyRole::Enclosure, [-900.0; 3], [900.0; 3]);
        enclosure.name = "Enclosure".into();
        let mut file = body("trunnion", BodyMount::Axis { address: 'X' }, BodyRole::Trunnion, [0.0; 3], [1.0; 3]);
        file.shape = BodyShape::File { path: "Machines/umc.step".into(), sha256: None, component: Some("b_axis_table".into()) };
        m.models.push(enclosure);
        m.models.push(file);
        let c = run(&m, &[at(0.0, 0.0, 1, false), at(-50.0, 0.0, 2, false)], None);
        assert!(hits(&c).is_empty());
        assert!(c.not_checked.iter().any(|s| s.starts_with("cab (Enclosure)")), "{:?}", c.not_checked);
        assert!(c.not_checked.iter().any(|s| s.starts_with("trunnion")), "{:?}", c.not_checked);
        m.models.push(body("probe", BodyMount::Unassigned, BodyRole::Other, [0.0; 3], [1.0; 3]));
        let e = check_path(&m, &Kin, &[at(0.0, 0.0, 1, false)], None, SceneOptions::default(), &|| false).unwrap_err();
        assert_eq!(e.to_string(), "machine bodies not checked: probe not assigned");
    }

    #[test]
    fn bad_samples_are_refused_and_a_cancel_stops() {
        let m = machine(RapidMode::PerAxis);
        let short = JointSample { joints: vec![0.0], line: 7, rapid: false, straight: false, starts_run: false };
        assert!(matches!(check_path(&m, &Kin, &[short], None, SceneOptions::default(), &|| false), Err(SceneError::Bad(_))));
        let nan = at(f64::NAN, 0.0, 3, false);
        assert!(matches!(check_path(&m, &Kin, &[nan], None, SceneOptions::default(), &|| false), Err(SceneError::Bad(_))));
        let path = [at(0.0, 0.0, 1, false), at(-50.0, 0.0, 2, false)];
        assert_eq!(check_path(&m, &Kin, &path, None, SceneOptions::default(), &|| true), Err(SceneError::Cancelled));
    }
}
