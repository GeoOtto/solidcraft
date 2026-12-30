//! A new joint point on a fixture in the setup, where a person clicks in the view (George,
//! 2026-12-22: "all fixtures will have joint points and we can define a new one in position if we
//! need to"): on a flat face, or at the mouth of a hole, read from the fixture's exact model.

use std::path::Path;

use solidcraft_cam_engrave::snap::SpotKind;
pub use solidcraft_cam_fixture::edit::nearest_the_middle;
use solidcraft_cam_fixture::edit::{joint_at_hole, joint_on_face, moved_on_face};
use solidcraft_cam_fixture::place::{Placement, frame_of, rigid};
use solidcraft_cam_fixture::{StockBox, place};
use solidcraft_doc::manufacture::model::{Frame, ModelRef, Setup, Vec3 as Point, Wcs};
use solidcraft_kernel::api::record::Vec3;

use super::manufacture::from_wcs;
use super::manufacture_fixture_edit::{Picked, face_corners, flat_face, hole_axis, hole_down_to, is_hole, pick_on};
use super::manufacture_fixture_solids::{design_to_wcs, read_model_for_picture};
use crate::schema::manufacture_fixtures::FaceRef;

/// A place on the face a joint point can snap to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointSpot {
    /// How far it is from the face's middle, along its X and Y, mm.
    pub off: [f64; 2],
    pub kind: SpotKind,
}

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
    /// What it can snap to there: the face's middle, corners, hole centers and the middles of its
    /// straight edges, or the hole's center. Empty until [`NewJoint::read_spots`].
    pub spots: Vec<JointSpot>,
    /// The model, and the body and face of it the joint point is on.
    model: ModelRef,
    face: (String, usize),
    /// The fixture's place in the setup's WCS, and the WCS in the design.
    place: Frame,
    wcs: Wcs,
}

impl NewJoint {
    /// Reads what it can snap to from the fixture's exact model, or takes it from `last`, read on
    /// the same face. A model that can't be read now offers nothing.
    pub fn read_spots(&mut self, folder: &Path, last: Option<&Self>) {
        if self.hole {
            self.spots = vec![JointSpot { off: [0.0; 2], kind: SpotKind::Circle }];
            return;
        }
        let same = |l: &&Self| !l.hole && l.on == self.on && l.model == self.model && l.face == self.face && l.middle == self.middle;
        if let Some(last) = last.filter(same) {
            self.spots.clone_from(&last.spots);
            return;
        }
        let read = || {
            let import = read_model_for_picture(folder, &self.model)?;
            let body = &import.bodies.iter().find(|b| b.name == self.face.0)?.body;
            let frame = super::manufacture_toolpath::Frame::new(self.middle.origin, self.middle.x_axis, self.middle.z_axis).ok()?;
            super::manufacture_face_spots::spots_on(body, self.face.1, &frame, 0.0)
        };
        let spots = read().map(|on| on.spots).unwrap_or_default();
        let half = |e: &[[f64; 2]; 2]| [(e[0][0] + e[1][0]) / 2.0, (e[0][1] + e[1][1]) / 2.0];
        let points = spots.points.iter().map(|s| JointSpot { off: s.at, kind: s.kind });
        self.spots = points.chain(spots.edges.iter().map(|e| JointSpot { off: half(e), kind: SpotKind::EdgeMiddle })).collect();
    }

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

    /// Whether there is anything of the face clicked under a joint point `off` from its middle: a
    /// typed place can be past its edge or over a hole. A model that can't be read now says nothing.
    #[must_use]
    pub fn on_its_face(&self, folder: &Path, off: [f64; 2]) -> bool {
        let Some(import) = read_model_for_picture(folder, &self.model).filter(|_| !self.hole) else { return true };
        let Some(body) = import.bodies.iter().find(|b| b.name == self.face.0) else { return true };
        let at = self.frame(off);
        let above = std::array::from_fn(|k| at.origin[k] + at.z_axis[k] * LOOK_FROM);
        pick_on(&self.face.0, &body.body, above, at.z_axis.map(|v| -v)).is_some_and(|(far, hit)| hit.face == self.face.1 && far <= 2.0 * LOOK_FROM)
    }
}

/// How far above a face a joint point's place on it is looked at from, mm.
const LOOK_FROM: f64 = 0.1;

/// The joint point where a ray from the view (`origin`, `direction`, in the design) first meets a
/// fixture of `setup`; `None` where it meets none. `stock_box` as for `fixture_solids`.
///
/// # Errors
/// The fixtures can't be placed, a model can't be read, or the ray meets a jaw or a face nothing
/// can stand on, in words.
pub fn joint_from_click(
    setup: &Setup,
    stock_box: Option<StockBox>,
    folder: &Path,
    origin: Point,
    direction: Point,
) -> Result<Option<NewJoint>, String> {
    joint_from_click_past(setup, stock_box, folder, origin, direction, None)
}

/// The fixtures of `setup` as placed, without the bodies of fixture `past`, which a click goes through.
fn placed_past(setup: &Setup, stock_box: Option<StockBox>, past: Option<&str>) -> Result<Placement, String> {
    let mut placed = place(&setup.workholding, &setup.stock, stock_box).map_err(|e| e.to_string())?;
    placed.bodies.retain(|b| Some(b.fixture.as_str()) != past);
    Ok(placed)
}

/// How far along the ray it first meets a fixture other than `past`, in lengths of the ray's
/// direction; `None` where it meets none.
///
/// # Errors
/// As [`joint_from_click`].
pub(super) fn how_far(
    setup: &Setup,
    stock_box: Option<StockBox>,
    folder: &Path,
    origin: Point,
    direction: Point,
    past: &str,
) -> Result<Option<f64>, String> {
    let placed = placed_past(setup, stock_box, Some(past))?;
    let long: f64 = direction.iter().map(|d| d * d).sum();
    Ok(first_on_fixture(setup, &placed, folder, origin, direction)?.map(|first| first.far / long))
}

/// [`joint_from_click`] looking through fixture `past`.
pub(super) fn joint_from_click_past(
    setup: &Setup,
    stock_box: Option<StockBox>,
    folder: &Path,
    origin: Point,
    direction: Point,
    past: Option<&str>,
) -> Result<Option<NewJoint>, String> {
    let placed = placed_past(setup, stock_box, past)?;
    let Some(first) = first_on_fixture(setup, &placed, folder, origin, direction)? else { return Ok(None) };
    let (at, hit, along) = (first.at, first.hit, first.along);
    let Some(u) = setup.workholding.get(at) else { return Ok(None) };
    if first.jaw {
        return Err("that is a jaw, which moves: pick a face of the fixture that stays put".into());
    }
    let Some(f) = placed.fixtures.iter().find(|f| f.id == u.use_id()) else { return Ok(None) };
    let import = read_model_for_picture(folder, &u.def.model).ok_or("its model can't be read")?;
    let Some(body) = import.bodies.iter().find(|b| b.name == hit.body).map(|b| &b.body) else { return Ok(None) };
    let back = rigid(&f.frame, "place").map_err(|e| e.to_string())?.inverse();
    let toward = frame_of(&back);
    let seen = back.vector(along);
    let seen = [seen.x, seen.y, seen.z];
    // A click down a hole means the hole, whatever is at its bottom.
    let down = if hit.surface == "round" { Some(hit.face).filter(|f| is_hole(body, *f)) } else { hole_down_to(body, hit.face, hit.point, seen) };
    let face = FaceRef { body: hit.body.clone(), face: down.unwrap_or(hit.face) };
    let (middle, off) = match hit.surface {
        _ if down.is_some() => {
            let axis = hole_axis(&import, &face, 1)?;
            (joint_at_hole(&axis, &face_corners(body, face.face), hit.point, seen, &toward)?, [0.0; 2])
        }
        "plane" => {
            let flat = flat_face(&import, &face, "face")?;
            let middle = body.face_boxes().and_then(|b| b.get(hit.face).copied()).map_or(hit.point, |b| {
                let c = (b.min + b.max) * 0.5;
                [c.x, c.y, c.z]
            });
            joint_on_face(hit.point, flat.normal, middle, &toward)?
        }
        "round" => return Err("that round is open on a side, so it has no middle to stand on: pick the flat face, then type the place".into()),
        _ => return Err("pick a flat face, or a round hole".into()),
    };
    Ok(Some(NewJoint {
        on: u.use_id().to_string(),
        middle,
        off,
        hole: down.is_some(),
        spots: Vec::new(),
        model: u.def.model.clone(),
        face: (face.body, face.face),
        place: f.frame,
        wcs: setup.wcs.clone(),
    }))
}

/// What a ray from the view meets first on the fixtures of a setup.
pub(super) struct FirstHit {
    /// The fixture's place in the setup's workholding.
    pub at: usize,
    pub hit: Picked,
    /// A body that comes and goes with the jaws or moves with the opening.
    pub jaw: bool,
    /// How far along the ray it is, in lengths of the ray's direction squared.
    pub far: f64,
    /// The ray's direction in the setup's WCS.
    along: Vec3,
    /// The body's place in the WCS, and the model it is read from.
    pub frame: Frame,
    pub model: ModelRef,
}

/// The first face of a fixture of `setup`, placed as `placed`, on a ray in the design.
///
/// # Errors
/// A body's place can't be read, or a body's model can't be, so it may stand in front of the one met.
pub(super) fn first_on_fixture(
    setup: &Setup,
    placed: &Placement,
    folder: &Path,
    origin: Point,
    direction: Point,
) -> Result<Option<FirstHit>, String> {
    let m = design_to_wcs(&setup.wcs);
    let turned = |d: Point| Vec3::new(sum(&m, d, 0), sum(&m, d, 1), sum(&m, d, 2));
    let (from, along) = (turned(origin) + Vec3::new(m[3][0], m[3][1], m[3][2]), turned(direction));
    // Every body asked alone, and the nearest hit kept: distances are along the same ray.
    let mut best: Option<FirstHit> = None;
    let mut unread: Option<&str> = None;
    for b in &placed.bodies {
        let Some(at) = setup.workholding.iter().position(|u| u.use_id() == b.fixture) else { continue };
        let (Some(u), Some(f)) = (setup.workholding.get(at), placed.fixtures.iter().find(|f| f.id == b.fixture)) else { continue };
        let model = b.model.as_ref().unwrap_or(&u.def.model);
        let import = read_model_for_picture(folder, model);
        let Some(body) = import.as_ref().and_then(|m| m.bodies.iter().find(|i| i.name == b.body)) else {
            unread = Some(&u.def.name);
            continue;
        };
        let back = rigid(&b.frame, "body").map_err(|e| e.to_string())?.inverse();
        let (o, d) = (back.point(from), back.vector(along));
        let Some((far, hit)) = pick_on(&b.body, &body.body, [o.x, o.y, o.z], [d.x, d.y, d.z]) else { continue };
        if best.as_ref().is_none_or(|h| far < h.far) {
            // Jaws come and go, and move with the opening: what stands on one would not stay.
            let jaw = b.model.is_some() || b.frame != f.frame;
            best = Some(FirstHit { at, hit, jaw, far, along, frame: b.frame, model: model.clone() });
        }
    }
    match unread {
        // A jaw that can't be read is not drawn: the click would go through it to the bed.
        Some(name) if best.is_some() => {
            Err(format!("a piece of {name:?} can't be read, so what you clicked isn't sure: pick from the list, or type the place"))
        }
        _ => Ok(best),
    }
}

/// Row `i` of the matrix's turn (by columns) times `d`.
fn sum(m: &[[f64; 4]; 4], d: Point, i: usize) -> f64 {
    m[0][i] * d[0] + m[1][i] * d[1] + m[2][i] * d[2]
}

#[cfg(test)]
#[path = "manufacture_joint_point_tests.rs"]
mod tests;
