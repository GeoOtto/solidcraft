//! The boundaries of a 3D toolpath worked out from the design each time it is made, so they follow it: the
//! box round the machined bodies, or faces or bodies that are picked, each side moved by its own distance
//! (`Boundary3d::Box`), and the outline of picked faces (`Boundary3d::Faces`).

use solidcraft_cam_surface::{Frame as SurfaceFrame, Stop};
use solidcraft_doc::manufacture::model::{Boundary3d, BoundaryAround, Operation, Strategy};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::Body;
use solidcraft_math::Vec3;

use crate::Session;

use super::manufacture_clear_top::WorkPlane;
use super::manufacture_height_levels::frame_in;
use super::manufacture_toolpath::{Frame, RefKind, locate, parse_geometry_ref};

/// The box round what is picked in the toolpath's own axes (the setup's, or its work plane's), mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickedBox {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// The box a boundary round `around` starts from, its sides not moved yet: what the toolpath is held by,
/// for a form to draw. `editing`: the operation being changed, for the bodies it machines.
///
/// # Errors
/// Why there is none: a pick that is gone, nothing picked, or no such setup.
pub fn boundary_box(
    s: &Session,
    setup: &str,
    editing: Option<&str>,
    work_plane: Option<WorkPlane>,
    around: &BoundaryAround,
) -> Result<PickedBox, String> {
    let setup = s.doc.manufacture.setup(setup).ok_or_else(|| format!("no setup {setup:?}"))?;
    let st = s.world_state().map_err(|e| e.to_string())?;
    let machined = super::manufacture_own_model::machined_by(&st, setup, editing);
    let frame = frame_in(setup, work_plane.as_ref()).ok_or("the work plane could not be read")?;
    round_picked(&st, &machined, around, &frame)
}

/// Where the tool of `op` may go.
fn boundary_of(op: &Operation) -> Option<&Boundary3d> {
    match op.kind.strategy()? {
        Strategy::Adaptive3d { boundary, .. }
        | Strategy::Parallel3d { boundary, .. }
        | Strategy::SteepShallow3d { boundary, .. }
        | Strategy::Contour3d { boundary, .. } => Some(boundary),
        _ => None,
    }
}

/// The bodies the boundary of `op` names, or whose faces it does: a change to one changes the toolpath.
/// (A face named with no body is on one of the bodies machined.)
pub(super) fn bodies_read(op: &Operation) -> Vec<String> {
    match boundary_of(op) {
        Some(Boundary3d::Box { around: BoundaryAround::Bodies { bodies }, .. }) => bodies.clone(),
        Some(Boundary3d::Box { around: BoundaryAround::Faces { faces }, .. } | Boundary3d::Faces { faces }) => {
            faces.iter().filter_map(|f| parse_geometry_ref(f).0.map(String::from)).collect()
        }
        _ => Vec::new(),
    }
}

/// The box round what is picked, before its sides are moved. `machined`: the bodies the toolpath is made
/// from.
pub(super) fn round_picked(st: &ModelState, machined: &[String], around: &BoundaryAround, frame: &Frame) -> Result<PickedBox, String> {
    let whole = |names: &[String]| -> Result<Vec<Body>, String> {
        let gone = |n: &String| format!("its box goes round {n}, which is not in the design any more");
        names.iter().map(|n| st.body(n).map(|b| b.body.clone()).ok_or_else(|| gone(n))).collect()
    };
    let read = match around {
        BoundaryAround::Part => whole(machined)?,
        BoundaryAround::Bodies { bodies } => whole(bodies)?,
        BoundaryAround::Faces { faces } => faces_alone(st, machined, faces)?,
    };
    let mut all: Option<PickedBox> = None;
    for body in &read {
        let b = seen_box(body, frame).map_err(|why| format!("the box round what is picked can't be read: {why}"))?;
        all =
            Some(all.map_or(b, |a| PickedBox {
                min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
            }));
    }
    all.ok_or_else(|| "nothing is picked for its box to go round".to_string())
}

/// `rect` with its sides moved out by `offsets` (X-, X+, Y-, Y+; less than 0: in), as the region the
/// tool is held in. Refused where nothing is left between two sides: never the whole part instead.
pub(super) fn moved_out(rect: PickedBox, offsets: [f64; 4]) -> Result<Boundary3d, String> {
    let [left, right, front, back] = offsets;
    let (min, max) = ([rect.min[0] - left, rect.min[1] - front], [rect.max[0] + right, rect.max[1] + back]);
    if !(min[0] < max[0] && min[1] < max[1]) {
        return Err("its box is moved in so far that nothing is left inside it: make its offsets larger".into());
    }
    Ok(Boundary3d::Region { loops: vec![vec![[min[0], min[1]], [max[0], min[1]], [max[0], max[1]], [min[0], max[1]]]] })
}

/// The outer outlines of `faces` seen along the tool axis, grown by `grow`, as the region the tool is held
/// in. `bound`: how far their facets may stand off them.
pub(super) fn outline_of(
    st: &ModelState,
    machined: &[String],
    faces: &[String],
    frame: &Frame,
    bound: f64,
    grow: f64,
    stop: Stop,
) -> Result<Boundary3d, String> {
    let why = |e: String| format!("the outline of the faces picked for its boundary can't be read: {e}");
    let sheets = faces_alone(st, machined, faces)?;
    let bodies: Vec<(&Body, Vec<usize>)> = sheets.iter().map(|b| (b, Vec::new())).collect();
    let seen = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| why(e.to_string()))?;
    let (facets, bare, _) = super::manufacture_surface::facets_of(&bodies, &seen, bound, None).map_err(why)?;
    if !bare.is_empty() {
        return Err(why(format!("{} of them could not be turned into facets", bare.len())));
    }
    let loops = solidcraft_cam_surface::silhouette::outline(&facets, grow, stop).map_err(|e| e.to_string())?;
    if loops.is_empty() {
        return Err("the faces picked for its boundary have no outline seen along the tool".into());
    }
    Ok(Boundary3d::Region { loops })
}

/// The faces `picked`, each body's as a body of their own.
fn faces_alone(st: &ModelState, machined: &[String], picked: &[String]) -> Result<Vec<Body>, String> {
    let mut on: Vec<(&ModelBody, Vec<Vec3>)> = Vec::new();
    for reference in picked {
        let (b, face) = locate(st, machined, reference, RefKind::Face)?;
        let names = solidcraft_doc::naming::face_names(b);
        let name = names.get(face).ok_or_else(|| format!("`{reference}` has no name on its body"))?;
        let at = solidcraft_doc::naming::named_face_point(st, Some(&b.name), name)?;
        match on.iter_mut().find(|(o, _)| o.name == b.name) {
            Some((_, points)) => points.push(at),
            None => on.push((b, vec![at])),
        }
    }
    on.iter().map(|(b, at)| solidcraft_kernel::copy_faces(&b.body, at).map_err(|e| e.to_string())).collect()
}

/// The exact box of `body` seen in `frame`.
fn seen_box(body: &Body, frame: &Frame) -> Result<PickedBox, String> {
    let t = frame.point_in([0.0; 3]);
    let m = [
        [frame.x[0], frame.y[0], frame.z[0], 0.0],
        [frame.x[1], frame.y[1], frame.z[1], 0.0],
        [frame.x[2], frame.y[2], frame.z[2], 0.0],
        [t[0], t[1], t[2], 1.0],
    ];
    let b = solidcraft_kernel::transform_matrix(body, m).and_then(|b| b.exact_bounds()).map_err(|e| e.to_string())?;
    Ok(PickedBox { min: [b.min.x, b.min.y, b.min.z], max: [b.max.x, b.max.y, b.max.z] })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use solidcraft_doc::manufacture::model::{Wcs, WorkOffset};
    use solidcraft_kernel::FaceSurface;

    use super::super::manufacture_toolpath::tests::{plate, run};
    use super::*;

    #[test]
    fn a_box_goes_round_what_is_picked_and_each_side_moves_by_itself() {
        let (mut s, setup) = plate();
        run(&mut s, "solid.box", json!({"length": 30, "width": 20, "height": 10, "corner": [100, 0, 0], "operation": "new", "body_name": "Block"}));
        run(&mut s, "solid.cylinder", json!({"radius": 4, "height": 6, "base": [200, 50, 0], "operation": "new", "body_name": "Pin"}));
        let st = s.model.state();
        let names = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        let around = |a: BoundaryAround, frame: &Frame| round_picked(&st, &names(&["Block"]), &a, frame);
        let near = |r: PickedBox, want: [f64; 4]| {
            let got = [r.min[0], r.max[0], r.min[1], r.max[1]];
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6), "{got:?}, not {want:?}");
        };
        let level = Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 };
        let flat = Frame::of_wcs(&level).unwrap();
        let rect = around(BoundaryAround::Part, &flat).unwrap();
        near(rect, [100.0, 130.0, 0.0, 20.0]);
        assert!(rect.min[2].abs() < 1e-6 && (rect.max[2] - 10.0).abs() < 1e-6, "{rect:?}");
        let zero = Frame::of_wcs(&s.doc.manufacture.setup(&setup).unwrap().wcs).unwrap();
        let block = BoundaryAround::Bodies { bodies: names(&["Block"]) };
        assert_eq!(boundary_box(&s, &setup, None, None, &block), around(block.clone(), &zero));
        assert!(boundary_box(&s, "none", None, None, &BoundaryAround::Part).is_err());
        near(around(BoundaryAround::Bodies { bodies: names(&["Block", "Pin"]) }, &flat).unwrap(), [100.0, 204.0, 0.0, 54.0]);
        assert!(around(BoundaryAround::Bodies { bodies: names(&["Gone"]) }, &flat).unwrap_err().contains("Gone"));
        // A round wall by itself, and one end face of the block: as wide as they are, no wider.
        let on = |body: &str, keep: &dyn Fn(&FaceSurface) -> bool| {
            let b = st.body(body).unwrap();
            let all = solidcraft_doc::naming::face_names(b);
            let kept = (0..all.len()).filter(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(|f| keep(&f)));
            let faces: Vec<String> = kept.map(|i| format!("{body}::{}", all[i])).collect();
            assert!(!faces.is_empty(), "no such face on {body}");
            BoundaryAround::Faces { faces }
        };
        near(around(on("Pin", &|f| matches!(f, FaceSurface::Cylinder { .. })), &flat).unwrap(), [196.0, 204.0, 46.0, 54.0]);
        let end = |f: &FaceSurface| matches!(f, FaceSurface::Plane { normal, point } if normal.x.abs() > 0.99 && (point.x - 130.0).abs() < 1e-6);
        near(around(on("Block", &end), &flat).unwrap(), [130.0, 130.0, 0.0, 20.0]);
        // Seen from the side, X as before and up for Y.
        let side = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
        near(around(BoundaryAround::Part, &side).unwrap(), [100.0, 130.0, 0.0, 10.0]);
        // Each side by its own offset; nothing left is refused.
        let Ok(Boundary3d::Region { loops }) = moved_out(rect, [1.0, 2.0, 3.0, -4.0]) else { panic!("no region") };
        assert_eq!(loops.len(), 1);
        let corner = |k: usize| [loops[0][k][0], loops[0][k][1], 0.0];
        near(PickedBox { min: corner(0), max: corner(2) }, [99.0, 132.0, -3.0, 16.0]);
        assert!(moved_out(rect, [0.0, 0.0, -10.0, -10.0]).unwrap_err().contains("nothing is left"));
    }
}
