//! Picking a setup's tool axis and X by clicking the model (George, 2026-12-07: "It should just
//! let me select a face"). The setup form calls these with what was clicked; every direction is
//! read from exact geometry here, never from the mesh, and the form only shows and sends it.

use std::sync::Arc;

use serde_json::Value;
pub use solidcraft_cam_fixture::LIBRARY_FILE;
use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_fixture::holding::stock_holding;
pub use solidcraft_cam_fixture::holding::{JAW_TOP_TOL, JawsAbove, JawsOver, bar_under};
pub use solidcraft_cam_fixture::zero_places::{VisePlace, places_of};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{FixtureUse, Setup, SetupFinding, Stock, Tenon, Wcs};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel::api::eval::CurveEval as _;
use solidcraft_kernel::api::record::brep::Curve;

use super::manufacture::{from_wcs, held_box, part_bounds, setup_preview, stock_box};
use super::manufacture_true_shape as true_shape;
use crate::Session;

/// Shorter than this (as a unit vector's length) is no direction.
const TINY: f64 = 1e-6;

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: [f64; 3]) -> Option<[f64; 3]> {
    let l = dot(a, a).sqrt();
    (l.is_finite() && l > TINY).then(|| scale(a, 1.0 / l))
}
/// Components this close to 0 or ±1 read as exactly that, so a face square to the design saves
/// as clean numbers.
fn tidy(v: [f64; 3]) -> [f64; 3] {
    v.map(|c| {
        if c.abs() < 1e-9 {
            0.0
        } else if (c.abs() - 1.0).abs() < 1e-9 {
            c.signum()
        } else {
            c
        }
    })
}

/// What a click sets an axis from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clicked<'a> {
    /// A face of `body`: its outward normal.
    Face { body: &'a str, index: usize },
    /// An edge of `body`, clicked at `near`: along it, away from the end nearer the click.
    Edge { body: &'a str, index: usize, near: [f64; 3] },
}

/// The direction a click gives, in design coordinates: a flat face's outward normal, or a
/// straight edge from the end nearer the click towards the other.
pub fn direction(st: &ModelState, clicked: Clicked) -> Result<[f64; 3], String> {
    match clicked {
        Clicked::Face { body, index } => {
            let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
            match true_shape::direction_surface(&b.body, index)? {
                Some(FaceSurface::Plane { normal, .. }) => {
                    let n = normal.vec();
                    unit([n.x, n.y, n.z]).map(tidy).ok_or_else(|| "the face has no normal".to_string())
                }
                _ => Err("pick a flat face: an axis is taken square to a flat face".into()),
            }
        }
        Clicked::Edge { body, index, near } => {
            let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
            // The edge's own exact curve (Verify Vera, on #219): a line's own ends, anything
            // else refused, never points sampled along it.
            let exact = true_shape::direction_edge(&b.body, index)?;
            if !matches!(exact.curve, Curve::Line { .. }) {
                return Err("pick a straight edge: an axis is taken along a straight edge".into());
            }
            let c = solidcraft_kernel::record_curve(exact.parameters()).map_err(|_| "the edge could not be read".to_string())?;
            let [t0, t1] = exact.interval;
            let (Some(a), Some(e)) = (c.point(t0), c.point(t1)) else {
                return Err("the edge could not be read".into());
            };
            let (a, e) = ([a.x, a.y, a.z], [e.x, e.y, e.z]);
            let along = sub(e, a);
            let away = |p: [f64; 3]| dot(sub(p, near), sub(p, near));
            let along = if away(a) <= away(e) { along } else { scale(along, -1.0) };
            unit(along).map(tidy).ok_or_else(|| "the edge has no length".to_string())
        }
    }
}

/// `dir` laid square to tool axis `z`, as an X direction; `None` when it runs along `z`.
pub fn x_square_to(z: [f64; 3], dir: [f64; 3]) -> Option<[f64; 3]> {
    let z = unit(z)?;
    let flat = sub(dir, scale(z, dot(dir, z)));
    let l = dot(flat, flat).sqrt();
    (l > 1e-3 * dot(dir, dir).sqrt().max(TINY)).then(|| tidy(scale(flat, 1.0 / l)))
}

/// An X for tool axis `z` when the old X no longer fits: the design's X laid square to it, else
/// its Y.
pub fn x_for(z: [f64; 3], old_x: Option<[f64; 3]>) -> Option<[f64; 3]> {
    old_x.and_then(|x| x_square_to(z, x)).or_else(|| x_square_to(z, [1.0, 0.0, 0.0])).or_else(|| x_square_to(z, [0.0, 1.0, 0.0]))
}

/// Whether a clicked face can take zero's height for tool axis `z`: a flat face square to it.
/// The reason when not, for the form to say at the click.
pub fn zero_face(st: &ModelState, body: &str, index: usize, z: [f64; 3]) -> Result<(), String> {
    let n = direction(st, Clicked::Face { body, index }).map_err(|_| "pick a flat face to put zero on its height".to_string())?;
    let z = unit(z).ok_or_else(|| "set the tool axis first".to_string())?;
    if dot(n, z).abs() > 1.0 - 1e-9 {
        Ok(())
    } else {
        Err("that face is not square to the tool axis: pick one that is to put zero on its height".into())
    }
}

/// What a picked zero point is, for the form to say in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zero {
    /// A vertex, or the end of a straight edge nearer the click.
    Corner,
    /// The centre of a round edge.
    RoundCentre,
    /// A flat face's height; X and Y stay.
    FaceHeight,
}

/// What a picked `"<body>::<name>"` reference gives as a zero point.
pub fn zero_kind(st: &ModelState, geometry: &str) -> Option<Zero> {
    let (body, name) = geometry.rsplit_once("::")?;
    let b = st.body(body)?;
    if super::manufacture_zero::round_edge_center(b, name).is_some() {
        return Some(Zero::RoundCentre);
    }
    if solidcraft_doc::naming::vertex_names(b).iter().any(|n| n == name) {
        return Some(Zero::Corner);
    }
    if solidcraft_doc::naming::edge_names(b).iter().any(|n| n == name) {
        return Some(Zero::Corner);
    }
    solidcraft_doc::naming::face_names(b).iter().any(|n| n == name).then_some(Zero::FaceHeight)
}

/// The stock the form's `cam.setup.create` or `cam.setup.update` parameters `p` would make, in
/// the setup's WCS; nothing changes. The form reads it to start a fixed-size stock at the size a
/// stock around the part would be. Errors are the command's own words.
pub fn stock_of(s: &Session, p: &Value) -> Result<Stock, String> {
    setup_preview(s, p).map(|setup| setup.stock).map_err(|e| e.to_string())
}

/// What the view draws while the setup form is open: the WCS (zero and its axes) and the stock's
/// outline and faces, all in design coordinates. Display only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub origin: [f64; 3],
    pub x: [f64; 3],
    pub y: [f64; 3],
    pub z: [f64; 3],
    pub stock_edges: Vec<[[f64; 3]; 2]>,
    pub stock_faces: Vec<Vec<[f64; 3]>>,
    /// Every joint point of the setup's fixtures; none while they can't be placed.
    pub joints: Vec<ShownJoint>,
    /// The flat named places of the setup's fixtures zero can go on.
    pub zero_places: Vec<super::manufacture_zero_click::ZeroPlace>,
    /// The side of the stock or the part zero is on along each setup axis, where it is on one. An
    /// earlier setup's result has no sides a zero can be kept on: the part's alone then.
    pub zero_sides: [Option<super::manufacture_zero_click::SideOn>; 3],
    /// The setup itself, and its stock's box when the stock is a body or an earlier setup's
    /// result: what its fixtures are drawn from.
    pub made: Option<Arc<(Setup, Option<StockBox>)>>,
    /// The vises whose jaws stand above the stock or the part, by the library's jaw heights.
    pub jaws_above: Vec<JawsAbove>,
    /// The bar under the part there is to hold it by while its sides get cut, mm ([`bar_under`]).
    pub bar_under: Option<f64>,
    /// The vises that must open further to hold the stock than they are listed to, or are opened
    /// to a typed length that is not on it.
    pub open_too_far: Vec<SetupFinding>,
    /// How far each vise's jaws are open, by what the setup knows it by, mm.
    pub openings: Vec<(String, f64)>,
    /// Of those, the ones (by what the setup knows them by) that open wide enough with jaws
    /// reversed: which (the fixed one, the moving one), and how wide that is, mm.
    pub wide_reversed: Vec<(String, [bool; 2], f64)>,
    /// What is wrong with jaws the setup reverses.
    pub reversed: Vec<SetupFinding>,
    /// Whether both jaws of a vise, only its fixed one and only its moving one can be reversed, by
    /// what the setup knows it by. A vise whose model isn't read yet is not in it.
    pub can_reverse: Vec<(String, [bool; 3])>,
    /// Why a fixture doesn't hold the stock's dovetail: it doesn't fit, or there are no jaws for it.
    pub dovetail: Vec<SetupFinding>,
    /// What is wrong with where vises are joined to the part or stock (jaws that miss it, or a
    /// point that is gone), and with two different jaws on one.
    pub joined: Vec<SetupFinding>,
    /// Where fixtures are joined by a point of their own, by what the setup knows them by, in design
    /// coordinates.
    pub piece_joints: Vec<(String, [f64; 3])>,
    /// Bodies the kernel can't measure (a damaged face), taken as big as their picture here: the
    /// setup can't be saved with one as its stock until it is mended.
    pub off_picture: Vec<String>,
}

/// A joint point of a fixture in the setup, to draw and click.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownJoint {
    /// The fixture it is on, by what the setup knows it by.
    pub on: String,
    /// Its place in that fixture's list, from 1.
    pub station: u32,
    /// In design coordinates.
    pub at: [f64; 3],
    /// What stands on it.
    pub holds: Option<String>,
}

/// Sides of a round stock's drawn outline.
const ROUND_SIDES: usize = 48;

/// The setup the form's `cam.setup.create` or `cam.setup.update` parameters `p` would make, as
/// [`Preview`] draws it; nothing changes. Errors are the command's own words.
pub fn preview(s: &Session, p: &Value) -> Result<Preview, String> {
    let (drawn, off_picture) = super::manufacture::picture::allowed(|| drawn(s, p));
    drawn.map(|out| Preview { off_picture, ..out })
}

fn drawn(s: &Session, p: &Value) -> Result<Preview, String> {
    let setup = setup_preview(s, p).map_err(|e| e.to_string())?;
    let setup = super::manufacture_stock_joint::follow(s, &setup).into_owned();
    let w = &setup.wcs;
    let y = cross(w.z_axis, w.x_axis);
    let mut out = Preview { origin: w.origin, x: w.x_axis, y, z: w.z_axis, ..Preview::default() };
    let boxed = |out: &mut Preview, min: [f64; 3], max: [f64; 3]| {
        let c = |i: usize| {
            from_wcs(
                w,
                [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }],
            )
        };
        for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
            out.stock_edges.push([c(a), c(b)]);
        }
        for f in [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]] {
            out.stock_faces.push(f.iter().map(|i| c(*i)).collect());
        }
    };
    // The block above the dovetail, then the tenon under it.
    let block = |out: &mut Preview, min: [f64; 3], max: [f64; 3], dovetail: Option<&Tenon>| match dovetail {
        Some(t) if t.height > 0.0 && t.height < max[2] - min[2] => {
            boxed(out, [min[0], min[1], min[2] + t.height], max);
            tenon(out, w, min, max, t);
        }
        _ => boxed(out, min, max),
    };
    match &setup.stock {
        Stock::Box { min, max, tenon } => block(&mut out, *min, *max, tenon.as_ref()),
        Stock::Cylinder { center, radius, z_min, z_max } => round(&mut out, w, *center, &[*radius], *z_min, *z_max),
        Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
            round(&mut out, w, *center, &[*outer_radius, *inner_radius], *z_min, *z_max)
        }
        // A body stock is drawn already, as itself: but not the setup's own, whose eye is off.
        Stock::Body { .. } => {
            let st = setup.stock_typed.as_ref().and_then(|_| s.world_state().ok());
            let own = st.iter().flat_map(|st| setup.stock.bodies().into_iter().filter_map(|n| st.body(&n)));
            for (_, line) in own.flat_map(|b| b.body.edge_faces_and_points()) {
                out.stock_edges.extend(line.windows(2).map(|w| [[w[0].x, w[0].y, w[0].z], [w[1].x, w[1].y, w[1].z]]));
            }
        }
        Stock::FromSetup { .. } => {
            if let Ok((min, max)) = stock_box("cam.setup.create", s, w, &setup.stock, 0) {
                block(&mut out, min, max, setup.stock.tenon());
            }
        }
    }
    let box_of = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } if !setup.workholding.is_empty() => held_box("cam.setup.create", s, &setup).ok(),
        _ => None,
    };
    let stock_at = solidcraft_cam_fixture::stock_bounds(&setup.stock, box_of).ok();
    let part_at = part_bounds("cam.setup.create", s, w, &setup.part_bodies).ok();
    out.bar_under = stock_at.as_ref().zip(part_at.as_ref()).and_then(|(stock, part)| {
        let past = |k: usize| part.0[k] - stock.0[k] > JAW_TOP_TOL || stock.1[k] - part.1[k] > JAW_TOP_TOL;
        bar_under(stock, part).filter(|_| past(0) || past(1))
    });
    if !setup.workholding.is_empty()
        && let Ok(placed) = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, box_of)
    {
        out.joints = solidcraft_cam_fixture::joints(&setup.workholding, &placed)
            .into_iter()
            .map(|j| ShownJoint { on: j.on, station: j.station, at: from_wcs(w, j.frame.origin), holds: j.holds })
            .collect();
        out.joined = setup.findings.iter().chain(&placed.findings).filter(|f| of_a_joint(f)).cloned().collect();
        out.piece_joints = super::manufacture_piece_joint::points(&setup, &placed);
        let too_far = |f: &&SetupFinding| matches!(f, SetupFinding::OpeningOutOfRange { .. } | SetupFinding::OpeningNotOnStock { .. });
        out.openings = placed.fixtures.iter().filter_map(|f| Some((f.id.clone(), f.opening?))).collect();
        out.open_too_far = placed.findings.iter().filter(too_far).cloned().collect();
        let of_reversed = |f: &&SetupFinding| matches!(f, SetupFinding::JawsNotReversed { .. } | SetupFinding::OpeningTooSmall { .. });
        out.reversed = placed.findings.iter().filter(of_reversed).cloned().collect();
        let fitted = |id: &str| placed.fixtures.iter().find(|f| f.id == id).and_then(|f| f.jaw_set.as_deref());
        let can = |u: &FixtureUse| Some((u.use_id().to_string(), super::manufacture_reversed_jaws::can_turn(s, u, fitted(u.use_id()))?));
        out.can_reverse = setup.workholding.iter().filter_map(can).collect();
        let of_dovetail = |f: &&SetupFinding| match f {
            SetupFinding::TenonDoesNotFit { .. } => true,
            SetupFinding::JawSetMissing { wanted, .. } => wanted == "dovetail",
            _ => false,
        };
        out.dovetail = placed.findings.iter().filter(of_dovetail).cloned().collect();
        out.wide_reversed = setup
            .workholding
            .iter()
            .filter_map(|u| {
                let id = u.use_id();
                let found = out.open_too_far.iter().find(|f| matches!(f, SetupFinding::OpeningOutOfRange { fixture, .. } if fixture == id))?;
                let (which, wide) = super::manufacture_reversed_jaws::wide_enough(s, u, fitted(id), found)?;
                Some((id.to_string(), which, wide))
            })
            .collect();
        if let Some(stock) = &stock_at {
            let held = stock_holding(&setup.workholding, &setup.stock, box_of, &placed);
            out.jaws_above = held.jaws_above(stock, part_at.as_ref());
        }
    }
    let has_sides = !matches!(setup.stock, Stock::FromSetup { .. });
    out.zero_sides = super::manufacture_zero_click::side_on(stock_at.filter(|_| has_sides), part_at);
    out.zero_places = super::manufacture_zero_click::places(s, &setup);
    out.made = Some(Arc::new((setup, box_of)));
    Ok(out)
}

/// Whether `f` is about a vise joined to the part or stock, or two different jaws on one.
fn of_a_joint(f: &SetupFinding) -> bool {
    matches!(
        f,
        SetupFinding::JointMisses { .. }
            | SetupFinding::JointLost { .. }
            | SetupFinding::JointOffStation { .. }
            | SetupFinding::JointTiltsTable { .. }
            | SetupFinding::JawsMixed { .. }
    )
}

/// A box stock's dovetail tenon, in design coordinates: it runs the stock's length along
/// `t.along`, centered across it, `t.width` wide where it meets the block and wider by its
/// flank angle down to the stock's bottom (never wider than the block). Its top is the block's
/// own bottom face, so only its flanks, bottom and ends are added.
fn tenon(out: &mut Preview, w: &Wcs, min: [f64; 3], max: [f64; 3], t: &Tenon) {
    use solidcraft_doc::manufacture::model::StockAxis;
    let (along, across) = match t.along {
        StockAxis::X => (0, 1),
        StockAxis::Y => (1, 0),
    };
    let middle = (min[across] + max[across]) / 2.0;
    let most = (max[across] - min[across]) / 2.0;
    let top = (t.width / 2.0).clamp(0.0, most);
    let bottom = (t.width / 2.0 + t.height * t.angle.tan()).clamp(top, most);
    if !(top.is_finite() && bottom.is_finite()) {
        return;
    }
    // Corners: bit 0 the far end along the tenon, bit 1 the far side across it, bit 2 the top.
    let c = |i: usize| {
        let half = if i & 4 == 0 { bottom } else { top };
        let mut p = [0.0; 3];
        p[along] = if i & 1 == 0 { min[along] } else { max[along] };
        p[across] = if i & 2 == 0 { middle - half } else { middle + half };
        p[2] = if i & 4 == 0 { min[2] } else { min[2] + t.height };
        from_wcs(w, p)
    };
    // The bottom's outline, the four flank edges, and where the flanks meet the block.
    for (a, b) in [(0, 1), (2, 3), (0, 2), (1, 3), (0, 4), (1, 5), (2, 6), (3, 7), (4, 5), (6, 7)] {
        out.stock_edges.push([c(a), c(b)]);
    }
    for f in [[0, 1, 3, 2], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]] {
        out.stock_faces.push(f.iter().map(|i| c(*i)).collect());
    }
}

/// A round stock's rings at both ends (the first radius also gets its side), in design
/// coordinates.
fn round(out: &mut Preview, w: &Wcs, c: [f64; 3], radii: &[f64], z_min: f64, z_max: f64) {
    for (k, r) in radii.iter().enumerate() {
        let at = |i: usize, z: f64| {
            let a = std::f64::consts::TAU * i as f64 / ROUND_SIDES as f64;
            from_wcs(w, [c[0] + r * a.cos(), c[1] + r * a.sin(), z])
        };
        for i in 0..ROUND_SIDES {
            out.stock_edges.push([at(i, z_min), at(i + 1, z_min)]);
            out.stock_edges.push([at(i, z_max), at(i + 1, z_max)]);
            if k == 0 {
                out.stock_faces.push(vec![at(i, z_min), at(i + 1, z_min), at(i + 1, z_max), at(i, z_max)]);
            }
        }
        if k == 0 {
            out.stock_faces.push((0..ROUND_SIDES).map(|i| at(i, z_min)).collect());
            out.stock_faces.push((0..ROUND_SIDES).map(|i| at(i, z_max)).collect());
            for i in [0, ROUND_SIDES / 4, ROUND_SIDES / 2, 3 * ROUND_SIDES / 4] {
                out.stock_edges.push([at(i, z_min), at(i, z_max)]);
            }
        }
    }
}

#[cfg(test)]
#[path = "manufacture_pick_tests.rs"]
mod tests;
