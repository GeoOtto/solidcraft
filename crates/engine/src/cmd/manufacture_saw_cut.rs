//! `cam.saw_cut.plane`: a saw cut made by hand between two setups, turned between the stock
//! form's words (square to an axis of the earlier setup's WCS, at a value, keeping one side, or
//! along a flat face of the part) and the model's `SawCut` (a plane in design coordinates whose
//! normal points into the offcut). Read-only: the cut is stored with the stock through
//! `cam.setup.create` / `cam.setup.update`.

use serde_json::Value;
use solidcraft_kernel::FaceSurface;

use super::CommandSpec;
use super::manufacture_toolpath::{Frame, RefKind, locate};
use super::manufacture_true_shape as true_shape;
use crate::params::bad;
use crate::schema::manufacture_saw_cut::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const PLANE: TypedContract<SawCutPlaneParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.saw_cut.plane", "Saw Cut Plane", crate::checked!("cam.saw_cut.plane", plane))
    .icon("cam_stock")
    .contract(&PLANE)
    .output(output_schema_for::<SawCutPlane>)
    .noundo()
    .read_only()
    .doc_only()
    .params("setup: the earlier setup (its WCS); axis (x|y|z) + at (mm) + keep? (minus|plus) | face: flat face ref + flip? | point + normal (design) → point, normal (into the offcut), axis?, at?, keep?")];

const AXES: [&str; 3] = ["x", "y", "z"];

fn plane(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.saw_cut.plane";
    let r: SawCutPlaneParams = crate::schema::read(CMD, p)?;
    let setup = s.doc.manufacture.setup(&r.setup).ok_or_else(|| bad(CMD, format!("no setup {:?}", r.setup)))?;
    let frame = Frame::of_wcs(&setup.wcs).map_err(|e| bad(CMD, e))?;
    let finite = |v: &[f64; 3]| v.iter().all(|c| c.is_finite());
    let (point, normal) = match (&r.axis, &r.face, r.point, r.normal) {
        (Some(axis), None, None, None) => {
            let i = AXES.iter().position(|a| a.eq_ignore_ascii_case(axis)).ok_or_else(|| bad(CMD, "`axis` is x, y or z"))?;
            let at = r.at.filter(|v| v.is_finite()).ok_or_else(|| bad(CMD, "`at` is needed with `axis`: a finite number of mm"))?;
            let sign = match r.keep.as_deref().unwrap_or("minus") {
                "minus" => 1.0,
                "plus" => -1.0,
                _ => return Err(bad(CMD, "`keep` is minus or plus")),
            };
            let mut local = [0.0; 3];
            local[i] = at;
            let mut dir = [0.0; 3];
            dir[i] = sign;
            (frame.point_out(local), frame.dir_out(dir))
        }
        (None, Some(face), None, None) => {
            let st = s.world_state()?;
            let (b, index) = locate(&st, &setup.part_bodies, face, RefKind::Face).map_err(|e| bad(CMD, e))?;
            let Some(FaceSurface::Plane { normal, point }) =
                true_shape::direction_surface(&b.body, index).map_err(|e| bad(CMD, format!("`{face}`: {e}")))?
            else {
                return Err(bad(CMD, format!("`{face}` is not a flat face: a saw cut follows a flat face")));
            };
            let n = normal.vec();
            let sign = if r.flip { -1.0 } else { 1.0 };
            ([point.x, point.y, point.z], [n.x * sign, n.y * sign, n.z * sign])
        }
        (None, None, Some(point), Some(normal)) if finite(&point) && finite(&normal) => (point, normal),
        _ => return Err(bad(CMD, "give `axis` and `at`, or `face`, or `point` and `normal` (finite)")),
    };
    let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    if !(len > 1e-12 && len.is_finite()) {
        return Err(bad(CMD, "the cut's normal has no length"));
    }
    let normal = [normal[0] / len, normal[1] / len, normal[2] / len];
    // Read back in the WCS: the axis the normal runs along, if any.
    let local_n = {
        let o = frame.point_in([0.0; 3]);
        let q = frame.point_in(normal);
        [q[0] - o[0], q[1] - o[1], q[2] - o[2]]
    };
    let local_p = frame.point_in(point);
    let axis = (0..3).find(|&i| local_n[i].abs() > 1.0 - 1e-9);
    let out = SawCutPlane {
        point,
        normal,
        axis: axis.and_then(|i| AXES.get(i)).map(|a| (*a).to_string()),
        at: axis.and_then(|i| local_p.get(i).copied()),
        keep: axis.and_then(|i| local_n.get(i)).map(|n| if *n > 0.0 { "minus" } else { "plus" }.to_string()),
    };
    serde_json::to_value(out).map_err(|e| bad(CMD, e.to_string()))
}

/// The box a saw cut is drawn across in the view, in `setup`'s WCS: its stock's box when the
/// stock is a box, cylinder or tube, else the part bodies' exact box. `None` when neither reads.
pub fn saw_cut_box(s: &Session, setup: &str) -> Option<([f64; 3], [f64; 3])> {
    use solidcraft_doc::manufacture::model::Stock;
    let su = s.doc.manufacture.setup(setup)?;
    match &su.stock {
        Stock::Box { min, max, .. } => Some((*min, *max)),
        Stock::Cylinder { center, radius: r, z_min, z_max } | Stock::Tube { center, outer_radius: r, z_min, z_max, .. } => {
            Some(([center[0] - r, center[1] - r, *z_min], [center[0] + r, center[1] + r, *z_max]))
        }
        changed if su.stock_typed.is_some() => super::manufacture::stock_box("cam.saw_cut.plane", s, &su.wcs, changed, 0).ok(),
        _ => super::manufacture::part_bounds("cam.saw_cut.plane", s, &su.wcs, &su.part_bodies).ok(),
    }
}

#[cfg(test)]
#[path = "manufacture_saw_cut_tests.rs"]
mod tests;
