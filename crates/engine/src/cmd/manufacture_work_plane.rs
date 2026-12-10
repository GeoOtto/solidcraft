//! `cam.work_plane.from_face`: a 3+2 operation's tilted work plane taken from a flat face of the
//! part (its tool axis along the face's outward normal), with the rotary angles the setup's
//! machine turns to for it, solved the way the post solves them. Read-only: the plane is stored
//! on the operation (`OperationKind::Positional`) through `cam.operation.create` / `update`.

use serde_json::{Value, json};
use solidcraft_cam_kinematics as cam_kinematics;
use solidcraft_doc::manufacture::model::{AxisKind, Machine};
use solidcraft_kernel::FaceSurface;

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, RefKind, locate};
use crate::params::bad;
use crate::schema::manufacture_work_plane::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const FROM_FACE: TypedContract<WorkPlaneFromFaceParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.work_plane.from_face", "Work Plane from Face", crate::checked!("cam.work_plane.from_face", from_face))
        .contract(&FROM_FACE)
        .output(output_schema_for::<WorkPlaneFromFace>)
        .noundo()
        .read_only()
        .doc_only()
        .params("setup: id; face: flat face ref; x_edge?: straight edge ref (plane X along it) → origin, x_axis, z_axis (WCS, for a positional operation), flat, rotaries [{address, degrees}], reachable?, why?")];

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// `a` with its share along unit `n` taken out, made unit; `None` when nothing is left.
fn across(a: [f64; 3], n: [f64; 3]) -> Option<[f64; 3]> {
    let v = sub(a, scale(n, dot(a, n)));
    let len = dot(v, v).sqrt();
    (len > 1e-9).then(|| scale(v, 1.0 / len))
}

/// Rounded to a millionth, and never `-0`, so the numbers read cleanly.
fn tidy(a: [f64; 3]) -> [f64; 3] {
    a.map(|c| {
        let r = (c * 1e9).round() / 1e9;
        if r == 0.0 { 0.0 } else { r }
    })
}

fn degrees(radians: f64) -> f64 {
    let d = (radians.to_degrees() * 1e6).round() / 1e6;
    if d == 0.0 { 0.0 } else { d }
}

/// The rotary angles `machine` turns to for tool axis `z` (WCS), solved as the post solves them,
/// or why it can't, in plain words. `None` for a machine without rotaries.
fn rotaries(machine: &Machine, z: [f64; 3]) -> Option<std::result::Result<Vec<RotaryAngle>, String>> {
    let rotary: Vec<_> = machine.table_axes.iter().chain(&machine.head_axes).filter(|a| a.kind == AxisKind::Rotary).collect();
    if rotary.is_empty() {
        return None;
    }
    let kin = match cam_kinematics::TableTable::new(machine, cam_kinematics::table_table::WorkOffset::default()) {
        Ok(k) => k,
        Err(e) => return Some(Err(format!("{} can't be read for 3+2 work ({e})", machine.name))),
    };
    let letters: Vec<char> = kin.addresses().into_iter().skip(3).collect();
    Some(match kin.solve(z, None) {
        Ok(angles) => Ok(letters.iter().zip(&angles).map(|(l, a)| RotaryAngle { address: l.to_string(), degrees: degrees(*a) }).collect()),
        Err(cam_kinematics::KinematicsError::OutOfLimits { .. }) => {
            let travel: Vec<String> = rotary
                .iter()
                .filter_map(|a| match (a.limits.min, a.limits.max) {
                    (Some(lo), Some(hi)) => Some(format!("{} {}° to {}°", a.address, degrees(lo), degrees(hi))),
                    _ => None,
                })
                .collect();
            Err(format!("{} can't turn this face up to the spindle within its travel ({})", machine.name, travel.join(", ")))
        }
        Err(e) => Err(format!("{} can't turn this face up to the spindle ({e})", machine.name)),
    })
}

fn from_face(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.work_plane.from_face";
    let r: WorkPlaneFromFaceParams = crate::schema::read(CMD, p)?;
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?.clone();
    let wcs = Frame::of_wcs(&setup.wcs).map_err(|e| bad(CMD, e))?;
    let st = s.world_state()?;
    let (b, index) = locate(&st, &setup.part_bodies, &r.face, RefKind::Face).map_err(|e| bad(CMD, e))?;
    let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, index) else {
        return Err(bad(CMD, format!("`{}` is not a flat face: pick a flat face to tilt to", r.face)));
    };
    let n = normal.vec();
    // In the WCS: the face's outward normal is the tool axis, and the plane goes through the face.
    let z = wcs.dir_in([n.x, n.y, n.z]);
    let on_face = wcs.point_in([point.x, point.y, point.z]);
    let origin = scale(z, dot(on_face, z));
    let x = match &r.x_edge {
        Some(edge) => {
            let (eb, ei) = locate(&st, &setup.part_bodies, edge, RefKind::Edge).map_err(|e| bad(CMD, e))?;
            let all = eb.body.edge_faces_and_points();
            let pts = all.get(ei).map(|(_, p)| p.as_slice()).unwrap_or(&[]);
            let (Some(first), Some(last)) = (pts.first(), pts.last()) else {
                return Err(bad(CMD, format!("`{edge}` could not be read")));
            };
            let along = wcs.dir_in([last.x - first.x, last.y - first.y, last.z - first.z]);
            let straight = pts.iter().all(|q| {
                let d = wcs.dir_in([q.x - first.x, q.y - first.y, q.z - first.z]);
                let off = sub(d, scale(along, dot(d, along) / dot(along, along).max(1e-300)));
                dot(off, off).sqrt() < 1e-6
            });
            if !straight {
                return Err(bad(CMD, format!("`{edge}` is not a straight edge: X follows a straight edge")));
            }
            let length = dot(along, along).sqrt();
            if length < 1e-9 || dot(along, z).abs() > 1e-6 * length {
                return Err(bad(CMD, format!("`{edge}` does not lie in the face's plane: X follows an edge of the face")));
            }
            scale(along, 1.0 / length)
        }
        None => across([1.0, 0.0, 0.0], z).or_else(|| across([0.0, 1.0, 0.0], z)).ok_or_else(|| bad(CMD, "the face's normal has no direction"))?,
    };
    let flat = dot(z, [0.0, 0.0, 1.0]) > 1.0 - 1e-9;
    let machine = setup.machine.as_deref().and_then(|id| s.doc.manufacture.machines.iter().find(|m| m.id == id));
    let (rotaries, reachable, why) = match machine.and_then(|m| rotaries(m, z)) {
        None => (Vec::new(), None, None),
        Some(Ok(angles)) => (angles, Some(true), None),
        Some(Err(why)) => (Vec::new(), Some(false), Some(why)),
    };
    Ok(json!(WorkPlaneFromFace { origin: tidy(origin), x_axis: tidy(x), z_axis: tidy(z), flat, rotaries, reachable, why }))
}

#[cfg(test)]
#[path = "manufacture_work_plane_tests.rs"]
mod tests;
