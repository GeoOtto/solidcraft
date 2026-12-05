//! Reading the geometry a strategy cuts from a body, through the kernel interface only.
//!
//! The Manufacture workspace names faces and edges by its own ids and owns that naming; it turns
//! them into a body and face indices and asks here for the regions in the toolpath's frame.

use cad_values::{Plane, Region2, Vec3};
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::ToolpathError;

/// How far (mm) a face's vertices may sit off the plane and still be on it.
pub const ON_PLANE: f64 = 1e-6;

/// The plane at height `z` of a frame with `origin`, unit `x_axis` and unit `z_axis` (the
/// setup's WCS or a 3+2 work plane), whose 2D coordinates are the frame's X and Y.
pub fn frame_plane(origin: [f64; 3], x_axis: [f64; 3], z_axis: [f64; 3], z: f64) -> Result<Plane, ToolpathError> {
    let zv = Vec3::new(z_axis[0], z_axis[1], z_axis[2]).normalized().ok_or(ToolpathError::Parameter { name: "frame Z axis", value: f64::NAN })?;
    let xv = Vec3::new(x_axis[0], x_axis[1], x_axis[2]).normalized().ok_or(ToolpathError::Parameter { name: "frame X axis", value: f64::NAN })?;
    if xv.dot(zv).abs() > 1e-9 || !z.is_finite() {
        return Err(ToolpathError::Parameter { name: "frame axes (not perpendicular)", value: xv.dot(zv) });
    }
    let y = zv.cross(xv);
    let o = Vec3::new(origin[0], origin[1], origin[2]) + zv * z;
    Ok(Plane { origin: o, x: xv, y })
}

/// The regions of the upward-facing planar faces of `body` lying in `plane` (pocket floors,
/// a face's top), only those in `faces` when given, in the plane's coordinates.
pub fn floor_regions<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane, faces: Option<&[usize]>) -> Result<Vec<Region2>, ToolpathError> {
    let normal = plane.x.cross(plane.y);
    let on = kernel.planar_faces_on(body, plane, ON_PLANE).map_err(ToolpathError::kernel)?;
    Ok(on
        .into_iter()
        .filter(|f| faces.is_none_or(|want| want.contains(&f.face)))
        .filter(|f| f.outward.dot(normal) > 0.5)
        .flat_map(|f| f.regions)
        .collect())
}

/// `body`'s cross-section by `plane`: the material at that height, for an outside contour.
pub fn section_regions<K: Regions>(kernel: &K, body: &K::Form, plane: &Plane) -> Result<Vec<Region2>, ToolpathError> {
    kernel.plane_section_regions(body, plane, ON_PLANE).map_err(ToolpathError::kernel)
}
