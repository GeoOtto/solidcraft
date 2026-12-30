//! The machine side: tool poses as machine joint values, checked against the axes' travel.
//!
//! [`MachineKinematics`] is what simulation needs from a machine model; the 5-axis table-table
//! kinematics of `crates/cam-kinematics` implements it (a two-line adapter), and [`ThreeAxis`]
//! serves a plain vertical mill.

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{AxisKind, Machine};

use crate::motion::Pose;
use crate::sim::{EventKind, SimEvent};

/// Why a machine could not place the tool.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum KinematicsError {
    /// No joint values put the tool there (for example a tool axis the rotaries cannot reach).
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The machine definition cannot be used.
    #[error("{0}")]
    Machine(String),
}

/// A rigid placement, local to machine coordinates: `p_machine = rotation · p + origin`, the
/// rotation row-major.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RigidPose {
    pub origin: [f64; 3],
    pub rotation: [[f64; 3]; 3],
}

impl RigidPose {
    pub const IDENTITY: RigidPose = RigidPose { origin: [0.0; 3], rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
}

/// A machine's kinematics, as simulation uses it.
pub trait MachineKinematics {
    /// The joint values (head axes, then table axes, as the [`Machine`] lists them; mm and radians)
    /// that put the tool tip at `tip` with axis `axis` (unit, tip to shank), both in the setup's
    /// WCS. `previous` is the last pose's joints, for choosing between solutions and unwinding.
    ///
    /// # Errors
    /// [`KinematicsError::Unreachable`] when no joint values do.
    fn joints(&self, tip: [f64; 3], axis: [f64; 3], previous: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError>;

    /// Where each axis's body is, one pose per axis in joint order, for machine-level collision.
    ///
    /// # Errors
    /// [`KinematicsError`] for joint values the machine cannot take.
    fn body_transforms(&self, joints: &[f64]) -> Result<Vec<RigidPose>, KinematicsError>;
}

/// A three-axis mill with its axes along machine X, Y and Z: the tool must stay along +Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreeAxis {
    /// Where the WCS zero is in machine coordinates (the work offset as probed).
    pub work_offset: [f64; 3],
    /// From the tool tip to the spindle's gauge line, mm: machine Z is the gauge line's height.
    pub tool_length: f64,
}

impl MachineKinematics for ThreeAxis {
    fn joints(&self, tip: [f64; 3], axis: [f64; 3], _previous: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
        if (axis[0].abs() + axis[1].abs()) > 1e-9 || axis[2] <= 0.0 {
            return Err(KinematicsError::Unreachable(format!("a three-axis machine holds the tool along +Z, not {axis:?}")));
        }
        Ok(vec![tip[0] + self.work_offset[0], tip[1] + self.work_offset[1], tip[2] + self.work_offset[2] + self.tool_length])
    }

    fn body_transforms(&self, joints: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
        if joints.len() != 3 {
            return Err(KinematicsError::Machine(format!("three joints expected, {} given", joints.len())));
        }
        Ok((0..3)
            .map(|i| {
                let mut origin = [0.0; 3];
                if let (Some(o), Some(v)) = (origin.get_mut(i), joints.get(i)) {
                    *o = *v;
                }
                RigidPose { origin, ..RigidPose::IDENTITY }
            })
            .collect())
    }
}

/// What [`check_travel`] found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TravelReport {
    /// One per move and axis, at the pose furthest past the limit.
    pub events: Vec<SimEvent>,
    /// The machine's rotary pivots are nominal, not its measured ones
    /// ([`Machine::pivot_measured`] is false on a machine with a rotary axis): every joint value,
    /// and so every travel finding, may be off by the pivots' error. Say so wherever this is shown.
    pub nominal: bool,
}

/// Every pose whose joints leave an axis's travel, or that the machine cannot reach, as events:
/// one per move and axis, at the pose furthest past the limit, with how far (mm or radians).
///
/// # Errors
/// [`KinematicsError::Machine`] when the joints do not match the machine's axes.
pub fn check_travel(machine: &Machine, kinematics: &dyn MachineKinematics, poses: &[Pose]) -> Result<TravelReport, KinematicsError> {
    let axes: Vec<_> = machine.head_axes.iter().chain(&machine.table_axes).collect();
    let mut found: std::collections::BTreeMap<(usize, char), SimEvent> = std::collections::BTreeMap::new();
    let mut previous: Option<Vec<f64>> = None;
    for pose in poses {
        let tip = [pose.tip.x, pose.tip.y, pose.tip.z];
        let axis = [pose.axis.x, pose.axis.y, pose.axis.z];
        let joints = match kinematics.joints(tip, axis, previous.as_deref()) {
            Ok(j) => j,
            Err(KinematicsError::Unreachable(_)) => {
                found.entry((pose.move_index, '?')).or_insert(SimEvent {
                    move_index: pose.move_index,
                    kind: EventKind::Unreachable,
                    depth: 0.0,
                    at: tip,
                    within_erosion: false,
                    in_cut_skin: false,
                    in_earlier_cut_skin: false,
                    went_in: false,
                    aside: None,
                });
                continue;
            }
            Err(e) => return Err(e),
        };
        if joints.len() != axes.len() {
            return Err(KinematicsError::Machine(format!("{} joints for {} axes", joints.len(), axes.len())));
        }
        for (axis_def, &value) in axes.iter().zip(&joints) {
            // No limit on an end (a continuous rotary) is never passed.
            let lim = axis_def.limits;
            let over = match (lim.min, lim.max) {
                (Some(lo), _) if value < lo => lo - value,
                (_, Some(hi)) if value > hi => value - hi,
                _ => 0.0,
            };
            if over > 1e-9 {
                let event = SimEvent {
                    move_index: pose.move_index,
                    kind: EventKind::OutOfTravel { axis: axis_def.address, value },
                    depth: over,
                    at: tip,
                    within_erosion: false,
                    in_cut_skin: false,
                    in_earlier_cut_skin: false,
                    went_in: false,
                    aside: None,
                };
                let slot = found.entry((pose.move_index, axis_def.address)).or_insert(event);
                // The deepest pose of the move, where it first went that far.
                if over > slot.depth {
                    *slot = event;
                }
            }
        }
        previous = Some(joints);
    }
    // A machine with no rotary axis has no pivots to measure.
    let nominal = !machine.pivot_measured && axes.iter().any(|a| a.kind == AxisKind::Rotary);
    Ok(TravelReport { events: found.into_values().collect(), nominal })
}
