//! What a face or edge is for machining: the cylinder, plane, cone, line or circle it is, also
//! where the design holds it as a free-form surface or curve that follows one within
//! [`TRUE_SHAPE`] (.0001 in). Some STEP files draw plain round holes that way, and Drill, Bore,
//! 2D Contour and the setup's picks then refused them (SurfCAM row 184, 2026-12-23).
//!
//! Only what the Manufacture commands read is the simpler shape. The design is never changed, and
//! the part checks (gouges, stock) still read its own faces.

use solidcraft_cam_toolpath::resolve::{ON_PLANE, TRUE_SHAPE};
use solidcraft_kernel::api::eval::CurveEval as _;
use solidcraft_kernel::api::record::brep::{Curve, Frame};
use solidcraft_kernel::{Body, FaceSurface};
use solidcraft_kernel_api::EdgeExact;
use solidcraft_kernel_api::picks::EdgeCircle;

/// The surface of face `face` of `b`, a free-form one as what it is within [`TRUE_SHAPE`].
pub fn face_surface(b: &Body, face: usize) -> Option<FaceSurface> {
    solidcraft_kernel::face_surface_within(b, face, TRUE_SHAPE)
}

/// [`face_surface`] for taking a direction, a plane or a zero from: a flat face must be flat within
/// [`ON_PLANE`]. One that is only flat within [`TRUE_SHAPE`] can lean .001 in per inch over a
/// short face, which a tool axis, a zero or a saw cut taken from it would carry across the part
/// (Verify Vera, 2026-12-23).
///
/// # Errors
/// In words, for a face that is nearly flat.
pub(crate) fn direction_surface(b: &Body, face: usize) -> Result<Option<FaceSurface>, String> {
    match face_surface(b, face) {
        Some(FaceSurface::Plane { .. }) => solidcraft_kernel::face_surface_within(b, face, ON_PLANE)
            .filter(|exact| matches!(exact, FaceSurface::Plane { .. }))
            .map(Some)
            .ok_or_else(|| "that face is not quite flat, so a direction or a zero taken from it could be off: pick another flat face".into()),
        found => Ok(found),
    }
}

/// [`edge_exact`] for taking a direction or a zero from: a free-form edge is a line only within
/// [`ON_PLANE`], for the reason [`direction_surface`] gives.
///
/// # Errors
/// In words, for an edge that can't be read or is nearly straight.
pub(crate) fn direction_edge(b: &Body, edge: usize) -> Result<EdgeExact, String> {
    let exact = b.edge_exact(edge).ok_or("the edge could not be read")?;
    if !free_form(&exact.curve) {
        return Ok(exact);
    }
    if let Some(curve) = line(&exact, ON_PLANE) {
        let EdgeExact { curve: own, form, interval } = exact;
        return Ok(EdgeExact { curve, form: Some(form.unwrap_or(own)), interval });
    }
    if line(&exact, TRUE_SHAPE).is_some() {
        return Err("that edge is not quite straight, so a direction or a zero taken from it could be off: pick another straight edge".into());
    }
    Ok(exact)
}

/// The circle edge `edge` of `b` lies on, a free-form one's within [`TRUE_SHAPE`].
pub(crate) fn edge_circle(b: &Body, edge: usize) -> Option<EdgeCircle> {
    solidcraft_kernel::edge_circle_within(b, edge, TRUE_SHAPE)
}

fn free_form(c: &Curve) -> bool {
    matches!(c, Curve::Spline { .. } | Curve::RationalSpline { .. })
}

/// Whether the design holds edge `edge` of `b` as a free-form curve, so its points may lie up to
/// [`TRUE_SHAPE`] off the line or arc it is read as.
pub(crate) fn is_free_form_edge(b: &Body, edge: usize) -> bool {
    b.edge_exact(edge).is_some_and(|e| free_form(&e.curve))
}

/// Edge `edge` of `b` exactly, as `Body::edge_exact` gives it; a free-form one that is a line or
/// circle within [`TRUE_SHAPE`] carries that as its `curve`, and its own curve as its `form`, so
/// points read along it are still its own.
pub(crate) fn edge_exact(b: &Body, edge: usize) -> Option<EdgeExact> {
    let exact = b.edge_exact(edge)?;
    if !free_form(&exact.curve) {
        return Some(exact);
    }
    let Some(curve) = line(&exact, TRUE_SHAPE).or_else(|| circle(b, edge)) else { return Some(exact) };
    let EdgeExact { curve: own, form, interval } = exact;
    Some(EdgeExact { curve, form: Some(form.unwrap_or(own)), interval })
}

fn circle(b: &Body, edge: usize) -> Option<Curve> {
    use solidcraft_math::prelude::*;
    let c = edge_circle(b, edge)?;
    let axis = c.axis.vec();
    let out = c.start - c.center;
    let x = (out - axis * out.dot(axis)).normalized()?;
    let y = axis.cross(x);
    let arr = |p: solidcraft_kernel_api::Vec3| [p.x, p.y, p.z];
    Some(Curve::Circle { frame: Frame { origin: arr(c.center), x_axis: arr(x), y_axis: arr(y) }, radius: c.radius })
}

/// The line from one end of `e` to the other, when all of it lies within `tol` (mm) of it and
/// runs onward. A shallow arc that close to its chord is a circle, not a line: a line's bow is
/// under .00125 of its length.
fn line(e: &EdgeExact, tol: f64) -> Option<Curve> {
    use solidcraft_math::prelude::*;
    let own = e.parameters();
    let controls = match own {
        Curve::Spline { points, .. } => points.len(),
        Curve::RationalSpline { homogeneous, .. } => homogeneous.len(),
        _ => return None,
    };
    let c = solidcraft_kernel::record_curve(own).ok()?;
    let [t0, t1] = e.interval;
    let n = controls.saturating_mul(4).clamp(24, 4096);
    let pts: Vec<_> = (0..=n).map(|i| c.point(t0 + (t1 - t0) * i as f64 / n as f64)).collect::<Option<_>>()?;
    let (a, b) = (*pts.first()?, *pts.last()?);
    let along = (b - a).normalized()?;
    let within = tol.min(0.00125 * a.dist(b));
    let on = pts.iter().all(|p| (*p - a).cross(along).len() <= within);
    let onward = pts.windows(2).all(|w| (w[1] - w[0]).dot(along) >= -1e-9);
    (on && onward).then_some(Curve::Line { start: [a.x, a.y, a.z], end: [b.x, b.y, b.z] })
}
