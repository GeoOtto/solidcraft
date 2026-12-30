//! A fixture joined by a point of its own to a point of the part, the stock or another fixture
//! ([`PieceJoint`]): where that puts it, written where fixtures' places are kept, so nothing that
//! places them needs to know of joints.

use solidcraft_cam_model::{FixtureDef, FixtureUse, Frame, PieceJoint, QuarterTurn};
use solidcraft_math::prelude::*;
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use crate::edit::joint_on_face;
use crate::place::{PlaceError, Placement, bottom_of, first_mount, frame_of, mount_place, rigid};

/// How far (mm, and of a direction's length) a place may differ and still be the same one: the old
/// numbers are then kept, so that reading a joint again puts nothing out of date.
const SAME_PLACE: f64 = 1e-6;
/// How far a direction may lean and still be square on the table.
const SQUARE: f64 = 1e-6;

/// The frame of a joint at `at` looking along `out`, its X the direction `along` laid square to that.
///
/// # Errors
/// In words, for a point or direction that is not finite or has no length.
pub fn looking_out(at: [f64; 3], out: [f64; 3], along: [f64; 3]) -> Result<Frame, String> {
    let x = Vec3::new(along[0], along[1], along[2]);
    // Any direction square to X, for a face that X stands square to: the axis X leans on least.
    let axis = [Vec3::X, Vec3::Y, Vec3::Z].into_iter().min_by(|a, b| x.dot(*a).abs().total_cmp(&x.dot(*b).abs())).unwrap_or(Vec3::Z);
    let z = x.cross(axis);
    joint_on_face(at, out, at, &Frame { origin: at, x_axis: along, z_axis: [z.x, z.y, z.z] }).map(|(frame, _)| frame)
}

/// A turn of `degrees` about Z; a quarter turn is exact.
fn turned(degrees: f64) -> Rigid3 {
    let whole = degrees.rem_euclid(360.0);
    let (c, s) = match whole {
        0.0 => (1.0, 0.0),
        90.0 => (0.0, 1.0),
        180.0 => (-1.0, 0.0),
        270.0 => (0.0, -1.0),
        a => (a.to_radians().det_cos(), a.to_radians().det_sin()),
    };
    Rigid3 { x: Vec3::new(c, s, 0.0), y: Vec3::new(-s, c, 0.0), z: Vec3::Z, shift: Vec3::ZERO }
}

/// Where joint `j` puts the fixture's model, in the axes `j.target` is given in.
fn model_place(j: &PieceJoint) -> Result<Rigid3, PlaceError> {
    let (own, target) = (rigid(&j.own, "joint")?, rigid(&j.target, "joint")?);
    if !(j.angle.is_finite() && j.offset.iter().all(|v| v.is_finite())) {
        return Err(PlaceError("the joint's distances and angle must be finite".into()));
    }
    // The two directions face each other: the fixture's own is turned over about X.
    let over = Rigid3 { x: Vec3::X, y: -Vec3::Y, z: -Vec3::Z, shift: Vec3::ZERO };
    let facing = if j.flip { Rigid3::IDENTITY } else { over };
    let away = Rigid3 { shift: Vec3::new(j.offset[0], j.offset[1], j.offset[2]), ..turned(j.angle) };
    Ok(own.inverse().then(&facing).then(&away).then(&target))
}

/// Where joint `j` puts the mount of a fixture `def`, in the axes `j.target` is given in: its
/// [`FixtureUse::at`], or its [`solidcraft_cam_model::Mount::at`] on another fixture.
///
/// # Errors
/// A frame that is not square, or a number that is not finite.
pub fn mount_at(def: &FixtureDef, j: &PieceJoint) -> Result<Frame, PlaceError> {
    Ok(frame_of(&rigid(first_mount(def), "mount")?.then(&model_place(j)?)))
}

/// Of `j`'s four quarter turns, the one that leaves the fixture nearest the way its model stands in
/// `now` (in the axes `j.target` is given in): the first of any as near.
///
/// # Errors
/// As [`mount_at`].
pub fn nearest_turn(j: &PieceJoint, now: &Frame) -> Result<f64, PlaceError> {
    let now = rigid(now, "place")?;
    let mut best = (f64::INFINITY, 0.0);
    for angle in [0.0, 90.0, 180.0, 270.0] {
        let by = model_place(&PieceJoint { angle, ..j.clone() })?.angle_to(&now);
        if by < best.0 - SAME_PLACE {
            best = (by, angle);
        }
    }
    Ok(best.1)
}

/// Puts every jointed fixture of `workholding` where its joint has it. One whose joint can't be
/// worked out stays where it was.
pub fn settle(workholding: &mut [FixtureUse]) {
    for u in workholding {
        let Some(j) = &u.joint else { continue };
        let Ok(at) = mount_at(&u.def, j) else { continue };
        let kept = |old: Option<Frame>| Some(old.filter(|o| same_place(o, &at)).unwrap_or(at));
        if j.to.is_some() {
            (u.at, u.config.on) = (kept(u.at), None);
        } else if let Some(on) = u.config.on.as_mut() {
            (on.at, on.turn, u.at) = (kept(on.at), QuarterTurn::R0, None);
        }
    }
}

fn same_place(a: &Frame, b: &Frame) -> bool {
    let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= SAME_PLACE);
    near(a.origin, b.origin) && near(a.x_axis, b.x_axis) && near(a.z_axis, b.z_axis)
}

/// The fixture on the table under the vise holding the stock, when a joint in between leaves it
/// tilted or turned an odd angle: the machine's axes and the setup's then don't run together, and no
/// place on the machine can be worked out from it.
#[must_use]
pub fn tilts_table(workholding: &[FixtureUse], placement: &Placement) -> Option<String> {
    let holder = solidcraft_cam_model::holding_use(workholding)?;
    let bottom = bottom_of(workholding, holder.use_id())?;
    let mut u = holder;
    let mut jointed = false;
    for _ in 0..workholding.len() {
        let Some(on) = &u.config.on else { break };
        jointed |= u.joint.is_some();
        u = workholding.iter().find(|o| o.use_id() == on.fixture)?;
    }
    let at = mount_place(workholding, placement, bottom.use_id())?;
    let along_axis = at.x_axis.iter().any(|c| (c.abs() - 1.0).abs() <= SQUARE);
    (jointed && !(along_axis && (at.z_axis[2] - 1.0).abs() <= SQUARE)).then(|| bottom.use_id().to_string())
}

#[cfg(test)]
#[path = "joint_tests.rs"]
mod tests;
