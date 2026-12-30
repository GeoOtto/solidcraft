//! A height taken from what holds the part (George, 2026-12-25: "I cant select the vise when
//! selecting heights"): a click in the view on a vise, jaw, riser, plate, clamp or parallel of the
//! setup's workholding gives the lowest and highest point of the face or edge under it, along the
//! toolpath's tool axis. These stand in no body of the design, so the view's own selection never
//! has them; a fixture that is a body of the design is selected and measured as the part is
//! (`cam.geometry.measure`).
//!
//! Everything is read off the exact models where the setup puts them, soft jaws as they are cut.

use std::path::Path;

use cad_geom::det::DetMath;

use solidcraft_doc::ModelBody;
use solidcraft_doc::manufacture::model::{HeightFrom, Setup, Vec3 as Point, Wcs, ZeroGeometry, ZeroPick};
use solidcraft_doc::naming::face_names;
use solidcraft_geom::Vec3Geom as _;
use solidcraft_kernel::{Body, FaceSurface};
use solidcraft_kernel_api::Vec3;

use super::manufacture::from_wcs;
use super::manufacture_fixture_solids::{FixtureSolids, copy_vises, design_to_wcs, solids_where};
use super::manufacture_probe_picks::{ProbeLook, begin_probe_look, nearest};
use super::manufacture_soft_jaws as soft_jaws;
use super::manufacture_toolpath::Frame;
use super::manufacture_true_shape::face_surface;
use crate::Session;

/// A click in the view, in design coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewClick {
    pub origin: Point,
    pub direction: Point,
    /// The same as if the click were as far beside as still means an edge under it.
    pub beside: (Point, Point),
}

/// What a click met of the workholding.
#[derive(Clone, Debug, PartialEq)]
pub struct HeightHit {
    /// How far along the click's ray, to weigh against what else is under the pointer.
    pub away: f64,
    /// The lowest and highest point of the face or edge, mm along the tool axis.
    pub z_min: f64,
    pub z_max: f64,
    /// The flat face square to the tool that was met, for a height to go on following; `None` on an
    /// edge or any other face, and where the face can't be told by name.
    pub from: Option<HeightFrom>,
}

/// How much of a flat face's normal runs along the tool when it is square to it.
const SQUARE: f64 = 1.0 - 1e-9;

/// A setup's workholding, taken off the design so it can be read away from the window's thread.
pub struct HeightLook {
    look: ProbeLook,
    frame: Frame,
}

/// Begins the read of what holds the part in `setup`, for heights along `plane`'s Z (origin, X and
/// Z in the WCS, of a toolpath on a tilted plane) or the WCS Z.
///
/// # Errors
/// The design can't be read or an axis is no axis, in words.
pub fn begin_height_look(s: &Session, setup: &Setup, plane: Option<(Point, Point, Point)>) -> Result<HeightLook, String> {
    let wcs = Frame::of_wcs(&setup.wcs)?;
    let frame = match plane {
        Some((origin, x, z)) => Frame::new(wcs.point_out(origin), wcs.dir_out(x), wcs.dir_out(z))?,
        None => wcs,
    };
    Ok(HeightLook { look: begin_probe_look(s, setup, true)?, frame })
}

fn v(p: Point) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

/// `click`'s ray in the WCS.
fn in_wcs(wcs: &Wcs, (origin, direction): (Point, Point)) -> (Vec3, Vec3) {
    let m = design_to_wcs(wcs);
    let turn = |d: Point| Vec3::new(row(&m, d, 0), row(&m, d, 1), row(&m, d, 2));
    (turn(origin) + Vec3::new(m[3][0], m[3][1], m[3][2]), turn(direction))
}

/// Row `i` of the matrix's turn (by columns) times `d`.
fn row(m: &[[f64; 4]; 4], d: Point, i: usize) -> f64 {
    m[0][i] * d[0] + m[1][i] * d[1] + m[2][i] * d[2]
}

fn low_high(heights: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    heights.fold(None, |acc: Option<(f64, f64)>, z| Some(acc.map_or((z, z), |(lo, hi)| (lo.min(z), hi.max(z)))))
}

/// How far the ray from `o` along the unit `d` passes from the segment `a`-`b`, as the view shows it.
fn seen_apart(o: Vec3, d: Vec3, a: Vec3, b: Vec3) -> f64 {
    let flat = |p: Vec3| (p - o) - d * (p - o).dot(d);
    let (a, along) = (flat(a), flat(b) - flat(a));
    let long = along.dot(along);
    let t = if long > 0.0 { (-a.dot(along) / long).clamp(0.0, 1.0) } else { 0.0 };
    (a + along * t).len()
}

impl HeightLook {
    /// What the click meets of the workholding, nearest first; `None` where it meets none.
    /// Once `cancel` says so, the fixtures not read yet are not.
    ///
    /// # Errors
    /// In words: the fixtures can't be placed, or none was met and one of them can't be read.
    pub fn click(&self, click: &ViewClick, cancel: &dyn Fn() -> bool) -> Result<Option<HeightHit>, String> {
        let (setup, folder) = (&self.look.setup, self.look.folder.as_deref().map(Path::new));
        // As the view draws them: a model unchanged on disk is not read again.
        let mut solids = solids_where(&setup.workholding, &setup.stock, folder, self.look.stock_box, cancel, true, &|_| true, &copy_vises(setup))?;
        if soft_jaws::wanted(&setup.workholding) {
            soft_jaws::cut_to_part(&mut solids, setup, &soft_jaws::held(setup, &self.look.st), cancel);
        }
        let mut hit = self.nearest_of(&solids, click);
        if let Some(h) = &mut hit {
            // Followed only if it is found again by its name where it was met: not on a jaw cut to
            // the part, nor on one of two bodies of one name.
            let there = |from: &HeightFrom| self.level(from, true, cancel).is_some_and(|z| (z - h.z_max).abs() < 1e-6);
            h.from = h.from.take().filter(there);
        }
        match solids.unchecked.first() {
            Some(u) if hit.is_none() => {
                let name = setup.workholding.iter().find(|w| w.use_id() == u.fixture).map_or(u.fixture.as_str(), |w| w.def.name.as_str());
                Err(format!("{name:?} can't be read: {}", u.reason))
            }
            _ => Ok(hit),
        }
    }

    /// How high the fixture face `from` names stands now, mm along the tool axis; `None` when it is
    /// gone, can't be read or no longer square to the tool. `as_drawn`: a model unchanged on disk is
    /// not read again.
    pub fn level(&self, from: &HeightFrom, as_drawn: bool, cancel: &dyn Fn() -> bool) -> Option<f64> {
        let HeightFrom::FixtureFace { fixture, body, face } = from else { return None };
        let geometry = ZeroGeometry::Face { name: face.clone() };
        let pick = ZeroPick::Fixture { fixture: fixture.clone(), body: body.clone(), geometry };
        let (point, normal) = self.look.flat_face(&pick, as_drawn, cancel)?;
        let z = self.frame.height(point);
        ((self.frame.height(point + normal) - z).abs() > SQUARE && z.is_finite()).then_some(z)
    }

    fn nearest_of(&self, solids: &FixtureSolids, click: &ViewClick) -> Option<HeightHit> {
        let (o, d) = in_wcs(&self.look.setup.wcs, (click.origin, click.direction));
        let (o2, d2) = in_wcs(&self.look.setup.wcs, click.beside);
        let unit = d * (1.0 / d.len());
        // How far on the model `beside` is from the click, at a point the click meets.
        let reach = |at: Vec3| {
            let t = (at - o2).dot(d2) / d2.dot(d2);
            (o2 + d2 * t - at).len()
        };
        let boxes: Vec<Body> = solids.parallels.iter().filter_map(|p| solidcraft_kernel::box_solid(v(p.min), v(p.max)).ok()).collect();
        let bodies = || solids.solids.iter().map(|s| (&s.solid, Some(s))).chain(boxes.iter().map(|b| (b, None)));
        let meets = |o: Vec3, d: Vec3| {
            bodies().filter_map(|(b, of)| nearest(b, o, d).map(|(far, face, at)| (far, (b, of), face, at))).min_by(|a, b| a.0.total_cmp(&b.0))
        };
        // Just past an outline is still the edge there.
        let past = || {
            let ring = (0..8).filter_map(|i| {
                let turn = f64::from(i) * std::f64::consts::FRAC_PI_4;
                let off = o2 - o;
                let round = |q: Vec3| q * turn.det_cos() + unit.cross(q) * turn.det_sin();
                meets(o + round(off), d + round(d2 - d))
            });
            ring.min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let (away, (body, of), face, at) = meets(o, d).or_else(past)?;
        let near = reach(at);
        let edges: Vec<(Vec<u32>, Vec<Vec3>)> = body.edge_faces_and_points();
        let on_face = || edges.iter().filter(|(on, _)| on.iter().any(|i| *i as usize == face)).map(|(_, points)| points);
        let height = |q: Vec3| self.frame.height(v(from_wcs(&self.look.setup.wcs, [q.x, q.y, q.z])));
        let from_ray = |points: &Vec<Vec3>| {
            points.windows(2).filter_map(|w| if let [a, b] = w { Some(seen_apart(o, unit, *a, *b)) } else { None }).reduce(f64::min)
        };
        let edge = on_face().filter_map(|points| from_ray(points).map(|far| (far, points))).min_by(|a, b| a.0.total_cmp(&b.0));
        let mut from = None;
        let (z_min, z_max) = if let Some((_, points)) = edge.filter(|(far, _)| *far <= near) {
            low_high(points.iter().map(|q| height(*q)))?
        } else {
            match face_surface(body, face) {
                Some(FaceSurface::Plane { normal, point }) if (height(point + normal.vec()) - height(point)).abs() > SQUARE => {
                    from = of.and_then(|s| {
                        let name = face_names(&ModelBody::new(s.body.clone(), s.solid.clone(), 0)).get(face).cloned()?;
                        Some(HeightFrom::FixtureFace { fixture: s.fixture.clone(), body: s.body.clone(), face: name })
                    });
                    (height(point), height(point))
                }
                _ => low_high(on_face().flatten().map(|q| height(*q)))?,
            }
        };
        (z_min.is_finite() && z_max.is_finite()).then_some(HeightHit { away, z_min, z_max, from })
    }
}

#[cfg(test)]
#[path = "manufacture_height_pick_tests.rs"]
mod tests;
