//! The rotary kinematics a post needs, as a trait so the post does not own the maths.
//!
//! `solidcraft-cam-kinematics`' `TableTable` (the Haas UMC B/C trunnions) implements it below;
//! tests use a closed-form table of their own. The angles are radians, one per rotary axis of the machine, head axes
//! first and then table axes, in the order `Machine` lists them (B then C on a UMC).

/// Tool axis to rotary angles, and the table's rotation.
pub trait RotaryKinematics {
    /// The rotary angles that bring `tool_axis_wcs` (unit, tip to shank, in the setup's WCS)
    /// parallel to the spindle. `previous` is the last angles posted, for picking between the
    /// two solutions and unwinding a continuous axis. `Err` when no solution is inside the limits.
    fn solve(&self, tool_axis_wcs: [f64; 3], previous: Option<&[f64]>) -> Result<Vec<f64>, String>;

    /// Where `v`, fixed to the table at all-zero rotaries, is once the table turns to `angles`,
    /// in machine-aligned axes. A rotation about the WCS origin only, so points and directions
    /// turn alike: under Haas DWO (G254) the control adds the pivot offsets itself and runs the
    /// program in machine-aligned axes, which is what the post writes for a 3+2 work plane.
    fn table_rotate(&self, angles: &[f64], v: [f64; 3]) -> [f64; 3];
}

/// The kinematics crate's table-table machine (the Haas UMC B/C trunnions).
impl RotaryKinematics for solidcraft_cam_kinematics::TableTable {
    fn solve(&self, tool_axis_wcs: [f64; 3], previous: Option<&[f64]>) -> Result<Vec<f64>, String> {
        solidcraft_cam_kinematics::TableTable::solve(self, tool_axis_wcs, previous).map_err(|e| e.to_string())
    }

    fn table_rotate(&self, angles: &[f64], v: [f64; 3]) -> [f64; 3] {
        solidcraft_cam_kinematics::TableTable::table_rotate(self, angles, v)
    }
}
