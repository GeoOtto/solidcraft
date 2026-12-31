//! SolidCraft CAM: machine definitions and five-axis kinematics.
//!
//! Pure maths on [`solidcraft_cam_model::Machine`]; no kernel, no meshes. The post (stream B)
//! uses [`TableTable::solve`] and [`TableTable::table_rotate`] for B/C values and DWO
//! coordinates; the simulation (stream E) uses [`TableTable::joints`],
//! [`TableTable::forward`] and [`TableTable::body_transforms`] to move the machine.
//!
//! Units follow the model: millimetres and radians, machine and WCS right-handed, the tool axis
//! from tip to shank. Machine data comes from the builder's public specifications.
#![forbid(unsafe_code)]

mod bodies;
pub mod frame;
pub mod haas_vertical;
pub mod mazak;
pub mod table_table;
pub mod umc;

pub use bodies::spindle_bodies;
pub use frame::{Mat3, Pose, Vec3};
pub use haas_vertical::{haas_shop_post_defaults, haas_verticals, published_tool_change, shown_name, super_mini_mill_2, timing, tool_setter, vf_2ss, vf_9, vm_3_2013, vm_3_2017, vm_6};
pub use mazak::mazak_vc_ez_16x;
pub use table_table::{
    DEFAULT_SINGULAR_TOLERANCE, KinematicsError, LimitViolation, RotarySolution, TableTable, TiltPreference, TiltedPlane, WorkOffset,
};
pub use umc::{pivot_is_nominal, umc_500, umc_750, with_mrzp};
