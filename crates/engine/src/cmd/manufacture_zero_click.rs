//! Zero from a click on a fixture in the view (George sets Z off the vise's bed on every vise job):
//! the clicked face, read from the fixture's exact model, stands for the named place it lies on
//! (the bed, the fixed jaw's face), so the pick follows the vise and never holds a loose point. On
//! none of them it is kept by the face's own name (George, 2026-12-29: zero on any fixture piece).

use std::path::Path;

use solidcraft_cam_fixture::zero_places;
use solidcraft_cam_fixture::{StockBox, place};
use solidcraft_doc::ModelBody;
use solidcraft_doc::manufacture::model::zero;
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureUse, Setup, ZeroGeometry, ZeroPick, ZeroRule};
use solidcraft_doc::naming::face_names;

use super::manufacture::from_wcs;
use super::manufacture_fixture_edit::flat_face;
use super::manufacture_fixture_piece::by_library_names;
use super::manufacture_fixture_solids::read_model_for_picture;
use super::manufacture_joint_point::first_on_fixture;
use crate::Session;
use crate::schema::manufacture_fixtures::FaceRef;

/// A flat named place of a fixture in the setup, where it stands now, in design coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct ZeroPlace {
    /// The fixture, by what the setup knows it by, and its place's id.
    pub fixture: String,
    pub place: String,
    pub point: [f64; 3],
    pub normal: [f64; 3],
    /// The setup axis it is square to and so sets: 0 X, 1 Y, 2 Z; `None` for one turned from them.
    pub axis: Option<usize>,
}

/// What a click on a fixture gives.
#[derive(Clone, Debug, PartialEq)]
pub struct ZeroClick {
    /// Where along the ray the fixture is met, in design coordinates: a part in front of it wins.
    pub at: [f64; 3],
    /// The fixture met.
    pub fixture: String,
    /// The pick of the named place the clicked face lies on, else of the face itself: a flat one,
    /// or a round one's axis. `None` for any other shape.
    pub pick: Option<ZeroPick>,
    /// The setup axes it can set, 0 X, 1 Y, 2 Z: the one a flat face is square to, the two a hole
    /// runs square to. None for one turned from them.
    pub axes: Vec<usize>,
}

/// Every flat named place of the setup's fixtures; none for one that can't be placed.
#[must_use]
pub fn places(s: &Session, setup: &Setup) -> Vec<ZeroPlace> {
    let ids = |u: &FixtureUse| -> Vec<String> {
        let of_vise = zero_places::places_of(&u.def).into_iter().map(|p| p.id().to_string());
        u.def.datums.iter().map(|d| d.id.clone()).chain(of_vise).collect()
    };
    let named: Vec<(String, String)> = setup.workholding.iter().flat_map(|u| ids(u).into_iter().map(|id| (u.use_id().to_string(), id))).collect();
    let picks: Vec<ZeroPick> = named.iter().map(|(f, d)| ZeroPick::Datum { fixture: f.clone(), datum: d.clone() }).collect();
    if picks.is_empty() {
        return Vec::new();
    }
    let rules = super::manufacture_zero::setup_rules(s, setup, &picks);
    let w = &setup.wcs;
    let axes = [w.x_axis, cross(w.z_axis, w.x_axis), w.z_axis];
    named
        .into_iter()
        .zip(rules)
        .filter_map(|((fixture, place), rule)| match rule {
            Ok(rule @ ZeroRule::Plane { point, normal }) => {
                let axis = axes.iter().position(|a| zero::on_axes(rule, &[*a]).is_ok());
                Some(ZeroPlace { fixture, place, point, normal, axis })
            }
            _ => None,
        })
        .collect()
}

/// Whether two planes are the same one, whichever way their normals are written.
#[must_use]
pub fn same_plane(a: &ZeroPlace, b: &ZeroPlace) -> bool {
    on_plane(b, a.point, a.normal)
}

/// Whether the plane through `point` square to `normal` is `p`'s.
fn on_plane(p: &ZeroPlace, point: [f64; 3], normal: [f64; 3]) -> bool {
    let off: [f64; 3] = std::array::from_fn(|k| point[k] - p.point[k]);
    let same_way = zero::on_axes(ZeroRule::Plane { point: p.point, normal: p.normal }, &[normal]).is_ok();
    same_way && dot(off, p.normal).abs() <= ON_THE_PLACE * dot(p.normal, p.normal).sqrt()
}

/// A side of a box zero is on: the part's (or else the stock's), and 0 low, 1 middle, 2 high.
pub type SideOn = (bool, usize);

/// The side zero is on along each axis: the stock's where it is on one, else the part's.
#[must_use]
pub fn side_on(stock: Option<([f64; 3], [f64; 3])>, part: Option<([f64; 3], [f64; 3])>) -> [Option<SideOn>; 3] {
    let of = |b: Option<([f64; 3], [f64; 3])>| b.map_or([None; 3], |(min, max)| sides_of_zero(min, max));
    let (stock, part) = (of(stock), of(part));
    std::array::from_fn(|k| stock[k].map(|side| (false, side)).or(part[k].map(|side| (true, side))))
}

/// The side of a box (0 low, 1 middle, 2 high) a setup's zero is on along each axis,
/// from the box in the setup's WCS; `None` where it is on none.
fn sides_of_zero(min: [f64; 3], max: [f64; 3]) -> [Option<usize>; 3] {
    std::array::from_fn(|k| [min[k], (min[k] + max[k]) * 0.5, max[k]].iter().position(|v| v.abs() <= zero::ZERO_AGREE_TOL))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// What a ray from the view (`origin`, `direction`, in the design) gives where it first meets a
/// fixture of `setup`; `None` where it meets none. `places` are the setup's ([`places`]).
///
/// # Errors
/// The fixtures can't be placed, in words.
pub fn on_fixture(
    setup: &Setup,
    stock_box: Option<StockBox>,
    places: &[ZeroPlace],
    folder: &Path,
    origin: [f64; 3],
    direction: [f64; 3],
) -> Result<Option<ZeroClick>, String> {
    let readable = |_: &FixtureUse, def: &FixtureDef| read_model_for_picture(folder, &def.model).is_some();
    let setup = &*by_library_names(setup, &readable);
    let placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    let Some(first) = first_on_fixture(setup, &placed, folder, origin, direction)? else { return Ok(None) };
    let Some(u) = setup.workholding.get(first.at) else { return Ok(None) };
    let to_wcs = solidcraft_cam_fixture::place::rigid(&first.frame, "body").map_err(|e| e.to_string())?;
    let design = |p: [f64; 3]| {
        let q = to_wcs.point(p.into());
        from_wcs(&setup.wcs, [q.x, q.y, q.z])
    };
    let at = design(first.hit.point);
    let fixture = u.use_id().to_string();
    let w = &setup.wcs;
    let axes = [w.x_axis, cross(w.z_axis, w.x_axis), w.z_axis];
    let sets = |rule: ZeroRule| (0..3).filter(|k| zero::on_axes(rule, &[axes[*k]]).is_ok()).collect::<Vec<_>>();
    let missed = || Ok(Some(ZeroClick { at, fixture: fixture.clone(), pick: None, axes: Vec::new() }));
    let import = read_model_for_picture(folder, &first.model).ok_or("its model can't be read")?;
    let body = import.bodies.iter().find(|b| b.name == first.hit.body).map(|b| ModelBody::new(b.name.clone(), b.body.clone(), 0));
    let name = body.as_ref().and_then(|b| face_names(b).get(first.hit.face).cloned());
    let itself = |geometry: ZeroGeometry| ZeroPick::Fixture { fixture: fixture.clone(), body: first.hit.body.clone(), geometry };
    if first.hit.surface != "plane" {
        use solidcraft_kernel::FaceSurface;
        let round = body.as_ref().and_then(|b| match solidcraft_kernel::face_surface(&b.body, first.hit.face)? {
            FaceSurface::Cylinder { origin, axis, .. } | FaceSurface::Cone { apex: origin, axis, .. } => Some((origin, origin + axis.vec())),
            _ => None,
        });
        let Some(((from, to), name)) = round.zip(name) else { return missed() };
        let (point, tip) = (design([from.x, from.y, from.z]), design([to.x, to.y, to.z]));
        let rule = ZeroRule::Line { point, direction: std::array::from_fn(|k| tip[k] - point[k]) };
        return Ok(Some(ZeroClick { at, axes: sets(rule), pick: Some(itself(ZeroGeometry::Axis { name })), fixture: fixture.clone() }));
    }
    let flat = flat_face(&import, &FaceRef { body: first.hit.body.clone(), face: first.hit.face }, "face")?;
    let point = design(flat.point);
    let tip = design(std::array::from_fn(|k| flat.point[k] + flat.normal[k]));
    let normal: [f64; 3] = std::array::from_fn(|k| tip[k] - point[k]);
    let axes = sets(ZeroRule::Plane { point, normal });
    let pick = match places.iter().find(|p| p.fixture == fixture && on_plane(p, point, normal)) {
        Some(place) => Some(ZeroPick::Datum { fixture: place.fixture.clone(), datum: place.place.clone() }),
        None => name.map(|name| itself(ZeroGeometry::Face { name })),
    };
    Ok(Some(ZeroClick { at, axes, pick, fixture: fixture.clone() }))
}

/// How far, mm, the clicked face of the model may be from the place it is taken for: a library's
/// numbers are typed or measured to about this.
const ON_THE_PLACE: f64 = 0.01;

#[cfg(test)]
#[path = "manufacture_zero_click_tests.rs"]
mod tests;
