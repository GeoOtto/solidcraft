//! A new joint point on a fixture in the setup, where a person clicks in the view (George,
//! 2026-12-22: "all fixtures will have joint points and we can define a new one in position if we
//! need to"): on a flat face, or at the mouth of a hole, read from the fixture's exact model.

use std::path::Path;

use solidcraft_cam_fixture::edit::{joint_on_face, moved_on_face};
use solidcraft_cam_fixture::place::{frame_of, rigid};
use solidcraft_cam_fixture::{StockBox, place};
use solidcraft_doc::manufacture::model::{Frame, Setup, Vec3 as Point, Wcs};
use solidcraft_kernel::api::record::Vec3;

use super::manufacture::from_wcs;
use super::manufacture_fixture_edit::{Picked, face_corners, flat_face, hole_axis, pick_on};
use super::manufacture_fixture_solids::{design_to_wcs, read_model_for_picture};
use crate::schema::manufacture_fixtures::FaceRef;

/// A joint point being made on a fixture of the setup.
#[derive(Clone, Debug, PartialEq)]
pub struct NewJoint {
    /// The fixture it is on, by what the setup knows it by.
    pub on: String,
    /// The middle of the face clicked, or the hole's mouth, in the fixture's model.
    pub middle: Frame,
    /// How far the click was from there, along the face's X and Y, mm; 0 for a hole.
    pub off: [f64; 2],
    /// A hole was clicked.
    pub hole: bool,
    /// The fixture's place in the setup's WCS, and the WCS in the design.
    place: Frame,
    wcs: Wcs,
}

impl NewJoint {
    /// The joint point `off` from the middle, in the fixture's model.
    #[must_use]
    pub fn frame(&self, off: [f64; 2]) -> Frame {
        moved_on_face(&self.middle, off)
    }

    /// Where that is in the design, to draw.
    #[must_use]
    pub fn shown(&self, off: [f64; 2]) -> Option<Point> {
        let at = rigid(&self.frame(off), "joint point").ok()?.then(&rigid(&self.place, "place").ok()?);
        Some(from_wcs(&self.wcs, frame_of(&at).origin))
    }
}

/// The joint point where a ray from the view (`origin`, `direction`, in the design) first meets a
/// fixture of `setup`; `None` where it meets none. `stock_box` as for `fixture_solids`.
///
/// # Errors
/// The fixtures can't be placed, a model can't be read, or the ray meets a jaw or a face nothing
/// can stand on, in words.
pub fn joint_from_click(setup: &Setup, stock_box: Option<StockBox>, folder: &Path, origin: Point, direction: Point) -> Result<Option<NewJoint>, String> {
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    let m = design_to_wcs(&setup.wcs);
    let turned = |d: Point| Vec3::new(sum(&m, d, 0), sum(&m, d, 1), sum(&m, d, 2));
    let (from, along) = (turned(origin) + Vec3::new(m[3][0], m[3][1], m[3][2]), turned(direction));
    // Every body asked alone, and the nearest hit kept: distances are along the same ray.
    let mut best: Option<(f64, usize, Picked, bool)> = None;
    for b in &placed.bodies {
        let Some(at) = setup.workholding.iter().position(|u| u.use_id() == b.fixture) else { continue };
        let (Some(u), Some(f)) = (setup.workholding.get(at), placed.fixtures.iter().find(|f| f.id == b.fixture)) else { continue };
        let Some(import) = read_model_for_picture(folder, b.model.as_ref().unwrap_or(&u.def.model)) else { continue };
        let Some(body) = import.bodies.iter().find(|i| i.name == b.body) else { continue };
        let back = rigid(&b.frame, "body").map_err(|e| e.to_string())?.inverse();
        let (o, d) = (back.point(from), back.vector(along));
        let Some((far, hit)) = pick_on(&b.body, &body.body, [o.x, o.y, o.z], [d.x, d.y, d.z]) else { continue };
        if best.as_ref().is_none_or(|(t, ..)| far < *t) {
            // Jaws come and go, and move with the opening: what stands on one would not stay.
            let jaw = b.model.is_some() || b.frame != f.frame;
            best = Some((far, at, hit, jaw));
        }
    }
    let Some((_, at, hit, jaw)) = best else { return Ok(None) };
    let Some(u) = setup.workholding.get(at) else { return Ok(None) };
    if jaw {
        return Err("that is a jaw, which moves: pick a face of the fixture that stays put".into());
    }
    let Some(f) = placed.fixtures.iter().find(|f| f.id == u.use_id()) else { return Ok(None) };
    let import = read_model_for_picture(folder, &u.def.model).ok_or("its model can't be read")?;
    let Some(body) = import.bodies.iter().find(|b| b.name == hit.body).map(|b| &b.body) else { return Ok(None) };
    let face = FaceRef { body: hit.body.clone(), face: hit.face };
    let back = rigid(&f.frame, "place").map_err(|e| e.to_string())?.inverse();
    let toward = frame_of(&back);
    let (middle, off) = match hit.surface {
        "plane" => {
            let flat = flat_face(&import, &face, "face")?;
            let middle = body.face_boxes().and_then(|b| b.get(hit.face).copied()).map_or(hit.point, |b| {
                let c = (b.min + b.max) * 0.5;
                [c.x, c.y, c.z]
            });
            joint_on_face(hit.point, flat.normal, middle, &toward)?
        }
        "round" => {
            let axis = hole_axis(&import, &face, 1)?;
            let d = back.vector(along);
            let a = Vec3::new(axis.axis[0], axis.axis[1], axis.axis[2]);
            // Out of the hole, toward whoever clicked it.
            let z = if a.dot(d) > 0.0 { -a } else { a };
            let o = Vec3::new(axis.origin[0], axis.origin[1], axis.origin[2]);
            let ends = face_corners(body, hit.face);
            let up = |p: &Point| (Vec3::new(p[0], p[1], p[2]) - o).dot(z);
            let mouth = ends.iter().map(up).max_by(f64::total_cmp).unwrap_or_else(|| up(&hit.point));
            let p = o + z * mouth;
            let p = [p.x, p.y, p.z];
            joint_on_face(p, [z.x, z.y, z.z], p, &toward)?
        }
        _ => return Err("pick a flat face, or a round hole".into()),
    };
    Ok(Some(NewJoint { on: u.use_id().to_string(), middle, off, hole: hit.surface == "round", place: f.frame, wcs: setup.wcs.clone() }))
}

/// Row `i` of the matrix's turn (by columns) times `d`.
fn sum(m: &[[f64; 4]; 4], d: Point, i: usize) -> f64 {
    m[0][i] * d[0] + m[1][i] * d[1] + m[2][i] * d[2]
}

#[cfg(test)]
#[path = "manufacture_joint_point_tests.rs"]
mod tests;
