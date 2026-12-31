//! Finds the picks of a copied toolpath on another design's part. A name says nothing there
//! (`Body1::Face3` is in every file), so a pick is known by its exact shape in its place in the
//! design: an edge by its ends and the points between, a face by its outline, its surface and the
//! side the metal is on. One match and it is picked; none, or two, and it is left out.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_doc::manufacture::model::{HeightFrom, HeightRef, Operation, OperationKind, SameSize, Setup, Strategy, ZeroGeometry, ZeroPick};
use solidcraft_doc::{ModelBody, ModelState, naming};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel_api::Vec3;
use solidcraft_kernel_api::topology::TopoLoop;
use solidcraft_math::prelude::*;

use super::manufacture_plane::{Plane, frame_of, whole_wall};
use super::manufacture_rebuild::MATCH_TOL;
use super::manufacture_toolpath::{RefKind, WallSide, format_geometry_ref, locate, wall_sides};
use super::manufacture_true_shape as true_shape;
use crate::Session;

type P = [f64; 3];

/// Points read along an edge, its ends among them.
const ALONG: usize = 5;
/// The most points kept of a face besides the one in its middle.
const ON_FACE: usize = 8;
/// How far a normal may turn and still be the same side of the same surface: the sine of .06°.
const SAME_WAY: f64 = 1e-3;
/// The most picks a copy may hold, and edges round one face.
const MAX_PICKS: usize = 100_000;
const MAX_EDGES: usize = 20_000;

/// An edge as points along it, end to end.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct EdgeShape(Vec<P>);

/// What a pick is, wherever it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "pick", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Shape {
    Edge { along: EdgeShape },
    /// `on` are points on it, the first inside its outline, where its normal out of the metal is `out`.
    Face { outline: Vec<EdgeShape>, on: Vec<P>, out: P },
}

/// The picks' shapes, by the names they have where they were copied.
pub(super) type Shapes = BTreeMap<String, Shape>;

/// Where each pick is here, by its name there; `None` for one that isn't.
pub type Found = BTreeMap<String, Option<String>>;

fn of(v: Vec3) -> P {
    [v.x, v.y, v.z]
}

fn vec3(p: P) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

fn near(a: P, b: P) -> bool {
    (vec3(a) - vec3(b)).length() <= MATCH_TOL
}

impl EdgeShape {
    fn read(b: &ModelBody, edge: usize) -> Option<Self> {
        let curve = b.body.edge_curve(edge)?;
        let [from, to] = curve.interval();
        let last = (ALONG - 1) as f64;
        (0..ALONG).map(|i| curve.point(from + (to - from) * i as f64 / last).map(of)).collect::<Option<Vec<P>>>().map(Self)
    }

    fn ends(&self) -> Option<[P; 2]> {
        Some([*self.0.first()?, *self.0.last()?])
    }

    fn is_sound(&self) -> bool {
        self.0.len() == ALONG && self.0.iter().all(sound)
    }
}

fn sound(p: &P) -> bool {
    p.iter().all(|v| v.is_finite())
}

impl Shape {
    /// Whether text from a clipboard may hold it.
    pub(super) fn is_sound(&self) -> bool {
        match self {
            Self::Edge { along } => along.is_sound(),
            Self::Face { outline, on, out } => {
                outline.len() <= MAX_EDGES
                    && outline.iter().all(EdgeShape::is_sound)
                    && (1..=ON_FACE + 1).contains(&on.len())
                    && on.iter().all(sound)
                    && sound(out)
            }
        }
    }
}

/// Whether all of `shapes` may be looked for.
pub(super) fn are_sound(shapes: &Shapes) -> bool {
    shapes.len() <= MAX_PICKS && shapes.values().all(Shape::is_sound)
}

/// The edges round face `face`; `None` where the body can't say.
fn edges_round(b: &ModelBody, face: usize) -> Option<Vec<usize>> {
    let mut out: Vec<usize> = Vec::new();
    for l in b.body.topology().face_loops(face)? {
        if let TopoLoop::Edges(edges) = l {
            out.extend(edges.iter().map(|(e, _)| *e as usize));
        }
    }
    // The seam of a round wall is run along twice.
    out.sort_unstable();
    out.dedup();
    Some(out)
}

fn face_shape(st: &ModelState, b: &ModelBody, face: usize) -> Option<Shape> {
    let outline: Vec<EdgeShape> = edges_round(b, face)?.into_iter().map(|e| EdgeShape::read(b, e)).collect::<Option<_>>()?;
    let names = naming::face_names(b);
    let inside = naming::named_face_point(st, Some(&b.name), names.get(face)?).ok()?;
    let out = b.body.face_normal_at(face, inside).ok().flatten()?;
    let mut on = vec![of(inside)];
    // More of the surface, spread over it: halfway to the outline from the point inside.
    let step = outline.len().div_ceil(ON_FACE).max(1);
    let halfway: Vec<P> =
        outline.iter().step_by(step).filter_map(|e| e.0.get(ALONG / 2)).map(|middle| of((inside + vec3(*middle)) * 0.5)).collect();
    on.extend(b.body.closest_to_points(&[face], &[], &halfway).ok()?.into_iter().flatten().map(|n| n.to));
    Some(Shape::Face { outline, on, out: of(out) })
}

/// The settings that name a face or an edge, so a name with no body (older files) is told from a
/// word such as `top`. One with its body (`Body1::Face3`) is a pick wherever it stands.
const PICKED: &[&str] = &["outline", "edges", "faces", "holes", "curves", "start", "end", "target", "bottom_face", "edge", "face"];

fn is_pick(key: &str, text: &str) -> bool {
    key != "text" && (text.contains("::") || PICKED.contains(&key))
}

/// The picks in `v`, which stands under `key`.
fn picks<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a str>) {
    match v {
        Value::String(text) if is_pick(key, text) => out.push(text),
        Value::Array(all) => all.iter().for_each(|v| picks(v, key, out)),
        Value::Object(all) => all.iter().for_each(|(key, v)| picks(v, key, out)),
        _ => {}
    }
}

/// Adds the shape of every pick of `op`, in a setup that machines `bodies`, to `shapes`.
pub(super) fn add_shapes(st: &ModelState, bodies: &[String], op: &Operation, shapes: &mut Shapes) {
    // Typed lines can hold anything, and pick nothing.
    if matches!(op.kind.strategy(), Some(Strategy::ManualNc(_))) {
        return;
    }
    let kind = serde_json::to_value(&op.kind).unwrap_or_default();
    let mut names = Vec::new();
    picks(&kind, "", &mut names);
    names.extend(op.same_size.iter().flat_map(|s| &s.left_out).map(String::as_str));
    for name in names {
        if shapes.contains_key(name) {
            continue;
        }
        let face = locate(st, bodies, name, RefKind::Face).ok().and_then(|(b, f)| face_shape(st, b, f));
        let shape = face.or_else(|| {
            let (b, e) = locate(st, bodies, name, RefKind::Edge).ok()?;
            Some(Shape::Edge { along: EdgeShape::read(b, e)? })
        });
        if let Some(shape) = shape {
            shapes.insert(name.to_string(), shape);
        }
    }
}

/// The look for copied picks on this design's part, with what it needs to run on any thread.
pub struct PickLook {
    pub(super) state: Arc<ModelState>,
    pub(super) bodies: Vec<String>,
    pub(super) shapes: Shapes,
}

impl PickLook {
    /// `None` when `stop` said so.
    #[must_use]
    pub fn run(&self, stop: &dyn Fn() -> bool) -> Option<Found> {
        let bodies: Vec<OneBody<'_>> =
            self.bodies.iter().filter_map(|name| self.state.body(name)).filter(|b| !b.body.is_mesh()).map(OneBody::of).collect();
        let mut out = Found::new();
        for (name, shape) in &self.shapes {
            if stop() {
                return None;
            }
            let mut at = bodies.iter().flat_map(|b| b.like(shape).into_iter().map(move |i| (b, i)));
            let one = at.next().filter(|_| at.next().is_none());
            out.insert(name.clone(), one.and_then(|(b, i)| b.called(shape, i)));
        }
        Some(out)
    }
}

/// A body looked at: where each of its edges ends, read once.
struct OneBody<'a> {
    body: &'a ModelBody,
    ends: Vec<Option<[P; 2]>>,
}

impl<'a> OneBody<'a> {
    fn of(body: &'a ModelBody) -> Self {
        let ends = |e: usize| {
            let curve = body.body.edge_curve(e)?;
            let [from, to] = curve.interval();
            Some([of(curve.point(from)?), of(curve.point(to)?)])
        };
        Self { body, ends: (0..body.body.edge_count()).map(ends).collect() }
    }

    fn called(&self, shape: &Shape, index: usize) -> Option<String> {
        let name = match shape {
            Shape::Edge { .. } => naming::edge_names(self.body).get(index)?.to_string(),
            Shape::Face { .. } => naming::face_names(self.body).get(index)?.to_string(),
        };
        Some(format_geometry_ref(&self.body.name, &name))
    }

    /// The edges or faces that are `shape`.
    fn like(&self, shape: &Shape) -> Vec<usize> {
        match shape {
            Shape::Edge { along } => (0..self.ends.len()).filter(|e| self.edge_is(*e, along)).collect(),
            Shape::Face { outline, on, out } => {
                let Some(inside) = on.first() else { return Vec::new() };
                let faces = self.body.body.faces_within(vec3(*inside), MATCH_TOL).unwrap_or_default();
                faces.into_iter().map(|(f, _)| f).filter(|f| self.face_is(*f, outline, on, *out)).collect()
            }
        }
    }

    /// Whether every one of `points` is on the face or edge given.
    fn holds(&self, faces: &[usize], edges: &[usize], points: &[P]) -> bool {
        self.body
            .body
            .closest_to_points(faces, edges, points)
            .is_ok_and(|on| on.len() == points.len() && on.iter().all(|n| n.as_ref().is_some_and(|n| n.distance <= MATCH_TOL)))
    }

    fn edge_is(&self, edge: usize, along: &EdgeShape) -> bool {
        let (Some(Some([a, b])), Some([from, to])) = (self.ends.get(edge), along.ends()) else { return false };
        // A closed one may start anywhere round.
        let closed = near(*a, *b) && near(from, to);
        let ends = closed || (near(*a, from) && near(*b, to)) || (near(*a, to) && near(*b, from));
        ends && self.holds(&[], &[edge], &along.0)
    }

    fn face_is(&self, face: usize, outline: &[EdgeShape], on: &[P], out: P) -> bool {
        let Some(mut round) = edges_round(self.body, face) else { return false };
        if round.len() != outline.len() {
            return false;
        }
        let Some(inside) = on.first() else { return false };
        let same_side = self.body.body.face_normal_at(face, vec3(*inside)).ok().flatten().is_some_and(|n| (n - vec3(out)).length() <= SAME_WAY);
        same_side
            && self.holds(&[face], &[], on)
            && outline.iter().all(|e| match round.iter().position(|r| self.edge_is(*r, e)) {
                Some(i) => {
                    round.swap_remove(i);
                    true
                }
                None => false,
            })
    }
}

/// What became of the picks of a toolpath brought to another design.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Settled {
    /// How many are not here, of how many.
    pub(super) missing: u32,
    pub(super) of: u32,
    /// A list of picks has none left: nothing picked can mean the whole part, so nothing is cut
    /// until a person has picked.
    pub(super) emptied: bool,
    /// Heights measured from what isn't here, at the number they came to there.
    pub(super) heights: Vec<(String, f64)>,
}

impl Settled {
    fn one(&mut self, here: bool) {
        self.of = self.of.saturating_add(1);
        self.missing = self.missing.saturating_add(u32::from(!here));
    }
}

/// Gives each pick of `op` the name it has here, and takes out those that aren't here.
///
/// # Errors
/// It can't be read any more without them.
pub(super) fn settle(op: &mut Operation, found: &Found) -> std::result::Result<Settled, serde_json::Error> {
    let mut out = Settled::default();
    if let Some(own) = op.model.take() {
        // Bodies are told apart by name alone.
        own.bodies.iter().for_each(|_| out.one(false));
        out.emptied = true;
    }
    if let Some(sized) = &mut op.same_size {
        sized.left_out = sized.left_out.iter().filter_map(|r| found.get(r).cloned().flatten()).collect();
    }
    if matches!(op.kind.strategy(), Some(Strategy::ManualNc(_))) {
        return Ok(out);
    }
    if let OperationKind::ThreeAxis(Strategy::Probe(probe)) | OperationKind::Positional { strategy: Strategy::Probe(probe), .. } = &mut op.kind {
        let had = !probe.picks.is_empty();
        probe.picks.retain(|p| {
            // A side of the stock's box is the stock's in any setup; everything else is known by name.
            let here = matches!(p, ZeroPick::Stock { geometry: ZeroGeometry::Face { name } | ZeroGeometry::Axis { name } } if name.starts_with(['+', '-']));
            out.one(here);
            here
        });
        out.emptied |= had && probe.picks.is_empty();
    }
    if let Some(passes) = super::manufacture_heights::passes_mut(&mut op.kind) {
        let now = [passes.top, passes.bottom, passes.clearance_height, passes.retract_height];
        if let Some(refs) = &mut passes.height_refs {
            let refs = &mut **refs;
            let each = [("Top", &mut refs.top), ("Bottom", &mut refs.bottom), ("Clearance", &mut refs.clearance), ("Retract", &mut refs.retract)];
            for ((name, height), z) in each.into_iter().zip(now) {
                let here = match &height.from {
                    HeightFrom::Face { face } => found.get(face).is_some_and(Option::is_some),
                    HeightFrom::FixtureFace { .. } => false,
                    _ => true,
                };
                if !here {
                    *height = HeightRef { from: HeightFrom::Absolute, offset: z, follows: false, lost_over_top: None };
                    out.heights.push((name.to_string(), z));
                }
            }
        }
    }
    let kind = renamed(serde_json::to_value(&op.kind)?, "", found, &mut out).unwrap_or_default();
    op.kind = serde_json::from_value(kind)?;
    // Which way it is turned came from a pick.
    out.emptied |= out.missing > 0 && matches!(op.kind, OperationKind::Positional { .. });
    Ok(out)
}

/// `v`, which stands under `key`, with its picks as they are called here. `None`: a pick that isn't
/// here. It goes out of its list, with what the list says of it.
fn renamed(v: Value, key: &str, found: &Found, out: &mut Settled) -> Option<Value> {
    Some(match v {
        Value::String(text) if is_pick(key, &text) => {
            let here = found.get(&text).cloned().flatten();
            out.one(here.is_some());
            Value::String(here?)
        }
        // Sketches and whole bodies are known by an id or a name alone.
        Value::Array(all) if ["sketch_curves", "bodies"].contains(&key) => {
            all.iter().for_each(|_| out.one(false));
            out.emptied |= !all.is_empty();
            Value::Array(Vec::new())
        }
        Value::Array(all) => {
            let missing = out.missing;
            let had = !all.is_empty();
            let its_own_pick = |v: &Value| {
                let own = v.as_object().into_iter().flatten().filter_map(|(key, v)| Some((key, v.as_str()?)));
                own.filter(|(key, text)| is_pick(key, text)).all(|(_, text)| found.get(text).is_some_and(Option::is_some))
            };
            let mut kept = Vec::with_capacity(all.len());
            for v in all {
                let stays = its_own_pick(&v);
                kept.extend(renamed(v, key, found, out).filter(|_| stays));
            }
            out.emptied |= had && kept.is_empty() && out.missing > missing;
            Value::Array(kept)
        }
        Value::Object(all) => Value::Object(
            all.into_iter()
                .map(|(key, v)| {
                    let v = renamed(v, &key, found, out).unwrap_or(Value::Null);
                    (key, v)
                })
                .collect(),
        ),
        other => other,
    })
}

/// The holes of `setup`'s part of one of `sizes` that run along the tool in `plane`: one wall of each.
pub(super) fn holes_of_size(s: &Session, st: &ModelState, setup: &Setup, plane: Option<&Plane>, sizes: &SameSize) -> Vec<String> {
    let Some(frame) = frame_of(setup, plane) else { return Vec::new() };
    let mut out = Vec::new();
    for b in setup.part_bodies.iter().filter_map(|name| st.body(name)).filter(|b| !b.body.is_mesh()) {
        let names = naming::face_names(b);
        let mut seen: Vec<usize> = Vec::new();
        for (face, name) in names.iter().enumerate() {
            let Some(FaceSurface::Cylinder { axis, radius, .. }) = true_shape::face_surface(&b.body, face) else { continue };
            let along = axis.vec().dot(vec3(frame.z)).abs() >= 1.0 - 1e-9;
            if along && sizes.has(2.0 * radius) && !seen.contains(&face) {
                seen.extend(whole_wall(b, face));
                out.push(format_geometry_ref(&b.name, name));
            }
        }
    }
    let mut sides = wall_sides(st, s, &setup.id, plane, &out).into_iter();
    out.retain(|_| sides.next().flatten() == Some(WallSide::Hole));
    out
}

#[cfg(test)]
#[path = "manufacture_paste_picks_tests.rs"]
mod tests;
