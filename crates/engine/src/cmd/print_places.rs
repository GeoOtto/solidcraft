//! The places of a callout that covers several (4X, TYP): one number on the print, a sub-number
//! on each place of the model, 24.1 to 24.4 (George's pick, 2026-12-24). Each place keeps its
//! faces, one point on the feature for its tag and the way that point faces, all read off the
//! model's exact faces and edges.
//!
//! Places are saved on a row only when the model has as many as the print calls out: with one too
//! many or too few nothing says which are meant. `print.places` is a person's answer to "how
//! many?" for a TYP with no number.

use serde_json::Value;
use solidcraft_doc::manufacture_print::{MAX_PLACES, PrintAnnotation, PrintCandidate, PrintFace, PrintPlace, PrintRow};
use solidcraft_kernel::api::record::Vec3;
use solidcraft_kernel::{Body, EdgeCurveKind, FaceSurface, affine};

use super::CommandSpec;
use super::print_match::{Ring, chamfer_of, same_ring};
use crate::params::bad;
use crate::schema::print_features::{PrintPlacesParams, PrintPlacesSet};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.places";
const CONTRACT: TypedContract<PrintPlacesParams> = TypedContract::new();
/// The most places a person may say a callout covers.
const MAX_COUNT: u32 = 999;
/// Points and lengths this close are one, model mm.
const SAME_MM: f64 = 1e-3;
/// Two directions are one when their cosine is this close to one either way.
const PARALLEL: f64 = 1.0 - 1e-9;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Print Callout's Places", crate::checked!("print.places", print_places))
    .begins_edit()
    .icon("measure")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintPlacesSet>)
    .params(
        "plane (the print's), row (balloon number), count (how many places a TYP callout with no number covers) → number, count, places \
         (how many got a sub-number: all of them when the model has as many of its size, else 0), on_model. One undo step.",
    )];

fn print_places(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintPlacesParams = crate::schema::read(CMD, p)?;
    if !(1..=MAX_COUNT).contains(&request.count) {
        return Err(bad(CMD, format!("`count` must be from 1 to {MAX_COUNT}")));
    }
    let prints = &s.doc.manufacture.prints;
    let index =
        prints.iter().position(|r| r.plane == request.plane).ok_or_else(|| bad(CMD, format!("no print on annotation plane {}", request.plane)))?;
    let mut record = prints[index].clone();
    let row = record.rows.iter_mut().find(|r| r.number == request.row).ok_or_else(|| bad(CMD, "not a row of this print"))?;
    if row.never_looked_for() {
        return Err(bad(CMD, "that row is a note, not a size"));
    }
    row.count_said = Some(request.count);
    if let Some(size) = row.size.as_mut() {
        size.count = request.count;
    }
    settle(row, &[]);
    let set = PrintPlacesSet {
        number: row.number,
        count: request.count,
        places: row.places.len(),
        on_model: row.size.as_ref().and_then(|z| z.candidates.first()).map(|c| c.places.len()).filter(|n| *n > 0),
    };
    let dimension = match &row.annotation {
        Some(PrintAnnotation::Dimension { plane, constraint }) => Some((*plane, constraint.clone())),
        _ => None,
    };
    super::manufacture::manufacture(s).prints[index] = record;
    // A dimension already on the model says the new count.
    if let Some((plane, id)) = dimension
        && let Some(c) = s.doc_mut().annotations.plane_mut(plane).and_then(|pl| pl.sketch.constraints.iter_mut().find(|c| c.id == id))
    {
        c.count = (request.count >= 2).then_some(request.count);
    }
    serde_json::to_value(set).map_err(|e| EngineError::Other(e.to_string()))
}

/// Puts the row's places on it from its first size, when that is the size meant and the model has
/// as many as the print calls out; none otherwise. A place already numbered, here or on `before`
/// (the row as it stood before the print was read again), keeps its sub-number: found by its face's
/// name, else by its point. New ones count on from the highest.
pub(super) fn settle(row: &mut PrintRow, before: &[PrintPlace]) {
    let old: Vec<PrintPlace> = if row.places.is_empty() { before.to_vec() } else { std::mem::take(&mut row.places) };
    row.places.clear();
    let Some(size) = &row.size else { return };
    if row.asks_count() || (size.status == "several" && !row.accepted) {
        return;
    }
    let Some(first) = size.candidates.first() else { return };
    if size.count < 2 || usize::try_from(size.count).ok() != Some(first.places.len()) {
        return;
    }
    let mut left = old.clone();
    let mut places = first.places.clone();
    let shares_a_face =
        |a: &PrintPlace, b: &PrintPlace| a.faces.iter().any(|f| f.name.is_some() && b.faces.iter().any(|g| f.body == g.body && f.name == g.name));
    for place in &mut places {
        let found = left.iter().position(|o| shares_a_face(o, place)).or_else(|| left.iter().position(|o| apart(o.at, place.at) <= SAME_MM));
        place.sub = found.map_or(0, |i| left.remove(i).sub);
    }
    let mut next = old.iter().map(|o| o.sub).max().unwrap_or(0);
    for place in places.iter_mut().filter(|p| p.sub == 0) {
        next = next.saturating_add(1);
        place.sub = next;
    }
    places.sort_by_key(|p| p.sub);
    row.places = places;
}

/// The places of one matched size, unnumbered: a hole's by its centres, a chamfer's or a round's by
/// its faces, the halves of one taken as one. In order across the model. None for sizes that are
/// not on one feature (a distance), and when any place could not be read.
pub(super) fn places_of(s: &Session, what: &str, size: f64, faces: &[PrintFace], at: &[[f64; 3]]) -> Vec<PrintPlace> {
    let found = match what {
        "hole" | "counterbore" | "countersink" => holes(s, size / 2.0, at),
        "chamfer" => chamfers(s, faces),
        "radius" | "diameter" => rounds(s, faces),
        _ => None,
    };
    let mut places = found.filter(|p| p.len() <= MAX_PLACES).unwrap_or_default();
    // Left to right, then front to back, then up, each to a micrometre.
    let grain = |v: f64| (v * 1e3).round() as i64;
    places.sort_by_key(|p| (grain(p.at[0]), grain(p.at[1]), grain(p.at[2])));
    places
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// How far `b` is along unit `n` from `a`.
fn along(a: [f64; 3], n: [f64; 3], b: [f64; 3]) -> f64 {
    affine::distance_along(a, n, b)
}

fn minus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(v: [f64; 3]) -> f64 {
    affine::unit_axis_direction(v, 0.0).map_or(0.0, |u| along([0.0; 3], u, v).abs())
}

fn apart(a: [f64; 3], b: [f64; 3]) -> f64 {
    length(minus(a, b))
}

fn turned(n: [f64; 3]) -> [f64; 3] {
    n.map(|v| 0.0 - v)
}

/// How far `p` is from the line through `origin` along unit `axis`.
fn off_line(p: [f64; 3], origin: [f64; 3], axis: [f64; 3]) -> f64 {
    let v = minus(p, origin);
    let run = along([0.0; 3], axis, v);
    length(minus(v, axis.map(|a| a * run)))
}

/// The middle of each edge of a face, with a round edge's centre and axis.
fn edges_of(body: &Body, face: usize) -> Vec<([f64; 3], Option<([f64; 3], [f64; 3])>)> {
    let loops = body.topology().face_edge_loops(face).unwrap_or_default();
    let middle = |e: u32| {
        let curve = usize::try_from(e).ok().and_then(|e| body.edge_curve(e))?;
        let [t0, t1] = curve.interval();
        let round = match curve.kind() {
            EdgeCurveKind::Circle { center, axis, .. } => Some((arr(center), arr(axis.into()))),
            _ => None,
        };
        Some((arr(curve.point(0.5 * (t0 + t1))?), round))
    };
    loops.iter().flatten().filter_map(|(e, _)| middle(*e)).collect()
}

fn outward(body: &Body, face: usize, at: [f64; 3]) -> Option<[f64; 3]> {
    body.face_normal_at(face, Vec3::from(at)).ok().flatten().map(arr)
}

/// A round face's axis: a point on it and its direction.
fn axis_of(body: &Body, face: usize) -> Option<([f64; 3], [f64; 3])> {
    match solidcraft_kernel::face_surface(body, face)? {
        FaceSurface::Cylinder { origin, axis, .. } => Some((arr(origin), arr(axis.into()))),
        FaceSurface::Cone { apex, axis, .. } => Some((arr(apex), arr(axis.into()))),
        FaceSurface::Torus { center, axis, .. } => Some((arr(center), arr(axis.into()))),
        _ => None,
    }
}

/// Which face of its body a kept face is on the model as it is now: its name says it once an edit
/// has numbered the faces anew. None when it is gone.
pub(super) fn index_now(st: &solidcraft_doc::ModelState, face: &PrintFace) -> Option<usize> {
    let b = st.body(&face.body)?;
    match &face.name {
        Some(name) => solidcraft_doc::naming::face_names(b).iter().position(|n| n == name),
        None => Some(face.index),
    }
}

/// One place's own size on the model as it is now, mm: its hole's or round's, or the leg of its
/// chamfer that the row's size is. None when its faces are gone or don't give it.
pub(super) fn own_size(s: &Session, size: &PrintCandidate, place: &PrintPlace) -> Option<f64> {
    let st = s.world_state().ok()?;
    place.faces.iter().find_map(|f| {
        let (b, index) = (st.body(&f.body)?, index_now(&st, f)?);
        if size.what == "chamfer" {
            let legs = chamfer_of(&b.body, index)?.legs.map(|(leg, _)| leg);
            return legs.into_iter().min_by(|x, y| (x - size.size).abs().total_cmp(&(y - size.size).abs()));
        }
        let radius = match solidcraft_kernel::face_surface(&b.body, index)? {
            FaceSurface::Cylinder { radius, .. } => radius,
            FaceSurface::Torus { minor, .. } if size.what == "radius" => minor,
            FaceSurface::Cone { .. } => {
                let rims = edges_of(&b.body, index).into_iter().filter_map(|(p, round)| round.map(|(c, _)| apart(p, c)));
                rims.reduce(f64::max)?
            }
            _ => return None,
        };
        Some(if size.what == "radius" { radius } else { 2.0 * radius })
    })
}

/// A round face of a hole: which, a point on its axis at the middle of its run, the axis, and half
/// the run.
struct Wall {
    body: String,
    index: usize,
    middle: [f64; 3],
    axis: [f64; 3],
    half: f64,
}

/// A cylinder or a cone of the model: its axis, and the radii a hole may be called by.
struct Round {
    body: usize,
    index: usize,
    origin: [f64; 3],
    axis: [f64; 3],
    radii: Vec<f64>,
}

/// Every round face of the solid bodies, read once for however many rows ask.
#[derive(Default)]
pub(super) struct RoundFaces(std::cell::OnceCell<Vec<Round>>);

impl RoundFaces {
    fn of(&self, st: &solidcraft_doc::ModelState) -> &[Round] {
        self.0.get_or_init(|| {
            let mut found = Vec::new();
            for (body, b) in st.bodies.iter().enumerate().filter(|(_, b)| !b.body.is_mesh()) {
                for index in 0..b.body.face_count().min(super::print_match::MAX_FACES) {
                    let (origin, axis, radii) = match solidcraft_kernel::face_surface(&b.body, index) {
                        Some(FaceSurface::Cylinder { origin, axis, radius }) => (arr(origin), arr(axis.into()), vec![radius]),
                        // A countersink's own face is a cone, whose wide end has the size.
                        Some(FaceSurface::Cone { apex, axis, .. }) => {
                            let rims = edges_of(&b.body, index).into_iter().filter_map(|(p, round)| round.map(|(c, _)| apart(p, c)));
                            (arr(apex), arr(axis.into()), rims.collect())
                        }
                        _ => continue,
                    };
                    found.push(Round { body, index, origin, axis, radii });
                }
            }
            found
        })
    }
}

/// The round faces of `radius` on the axis of each centre, each with the centre nearest it.
fn walls(s: &Session, round: &RoundFaces, radius: f64, at: &[[f64; 3]]) -> Option<Vec<Vec<Wall>>> {
    if at.is_empty() || at.len() > MAX_PLACES {
        return None;
    }
    let st = s.world_state().ok()?;
    let mut walls: Vec<Vec<Wall>> = at.iter().map(|_| Vec::new()).collect();
    for f in round.of(&st).iter().filter(|f| f.radii.iter().any(|r| (r - radius).abs() <= SAME_MM)) {
        let (index, origin, axis) = (f.index, f.origin, f.axis);
        let on: Vec<usize> = (0..at.len()).filter(|k| off_line(at[*k], origin, axis) <= SAME_MM).collect();
        let Some(b) = st.bodies.get(f.body).filter(|_| !on.is_empty()) else { continue };
        let runs: Vec<f64> = edges_of(&b.body, index).iter().map(|(p, _)| along(origin, axis, *p)).collect();
        let (lo, hi) = runs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        if !(lo.is_finite() && hi.is_finite()) {
            continue;
        }
        let on_axis = axis.map(|a| a * 0.5 * (lo + hi));
        let middle = [origin[0] + on_axis[0], origin[1] + on_axis[1], origin[2] + on_axis[2]];
        if let Some(k) = on.into_iter().min_by(|j, k| apart(at[*j], middle).total_cmp(&apart(at[*k], middle))) {
            walls[k].push(Wall { body: b.name.clone(), index, middle, axis, half: 0.5 * (hi - lo) });
        }
    }
    Some(walls)
}

/// A hole at each centre: its wall faces and the way its open end faces. Two holes from opposite
/// sides on one axis each take the faces nearer their own end.
fn holes(s: &Session, radius: f64, at: &[[f64; 3]]) -> Option<Vec<PrintPlace>> {
    let walls = walls(s, &RoundFaces::default(), radius, at)?;
    let st = s.world_state().ok()?;
    let mut names: std::collections::HashMap<String, std::sync::Arc<Vec<String>>> = std::collections::HashMap::new();
    let mut place = |(at, walls): (&[f64; 3], Vec<Wall>)| {
        let first = walls.first()?;
        let out = if along(*at, first.axis, first.middle) > 0.0 { turned(first.axis) } else { first.axis };
        let mut faces = Vec::with_capacity(walls.len());
        for w in walls {
            let named = names.entry(w.body.clone()).or_insert_with(|| st.body(&w.body).map(solidcraft_doc::naming::face_names).unwrap_or_default());
            faces.push(PrintFace { name: named.get(w.index).cloned(), body: w.body, index: w.index });
        }
        Some(PrintPlace { sub: 0, at: *at, out, faces })
    };
    at.iter().zip(walls).map(&mut place).collect()
}

/// The faces a row's own size is on, once it is told which, for lighting: its numbered places',
/// else the ones it was measured on, else the round faces of each hole its centres say. A bore of
/// the same size further along the same axis is another hole: only the one nearest its centre and
/// what touches that count. So of a hole through both sides of a slot only the near side counts:
/// nothing here tells it from two holes in line.
pub(super) fn faces_meant(s: &Session, round: &RoundFaces, row: &PrintRow, size: &PrintCandidate) -> Vec<(String, usize)> {
    let Ok(st) = s.world_state() else { return Vec::new() };
    let of = |f: &PrintFace| Some((f.body.clone(), index_now(&st, f)?));
    if !row.places.is_empty() {
        return row.places.iter().flat_map(|p| &p.faces).filter_map(of).collect();
    }
    if !size.faces.is_empty() || !matches!(size.what.as_str(), "hole" | "counterbore" | "countersink") {
        return size.faces.iter().filter_map(of).collect();
    }
    let walls = walls(s, round, size.size / 2.0, &size.at).unwrap_or_default();
    size.at.iter().zip(walls).flat_map(|(at, walls)| one_bore(*at, walls)).map(|w| (w.body, w.index)).collect()
}

/// Of round faces on one axis, the one nearest `at` along it and those that touch it end to end.
fn one_bore(at: [f64; 3], mut walls: Vec<Wall>) -> Vec<Wall> {
    let gap = |from: [f64; 3], half: f64, w: &Wall| (along(w.middle, w.axis, from).abs() - w.half - half).max(0.0);
    let off = |w: &Wall| (gap(at, 0.0, w), apart(at, w.middle));
    let nearest = (0..walls.len()).min_by(|j, k| {
        let (a, b) = (off(&walls[*j]), off(&walls[*k]));
        // Two that end at the same point tell apart by which is mostly there.
        if (a.0 - b.0).abs() <= SAME_MM { a.1.total_cmp(&b.1) } else { a.0.total_cmp(&b.0) }
    });
    let Some(nearest) = nearest else { return Vec::new() };
    let mut bore = vec![walls.swap_remove(nearest)];
    while let Some(k) = walls.iter().position(|w| bore.iter().any(|b| b.body == w.body && gap(b.middle, b.half, w) <= SAME_MM)) {
        bore.push(walls.swap_remove(k));
    }
    bore
}

/// A place for each chamfer face, both halves of a round one as one.
fn chamfers(s: &Session, faces: &[PrintFace]) -> Option<Vec<PrintPlace>> {
    let st = s.world_state().ok()?;
    let mut out: Vec<(PrintPlace, Option<Ring>)> = Vec::new();
    for f in faces {
        let body = &st.body(&f.body)?.body;
        let found = chamfer_of(body, f.index)?;
        if let Some(ring) = &found.ring
            && let Some((place, _)) = out.iter_mut().find(|(p, r)| p.faces[0].body == f.body && r.as_ref().is_some_and(|r| same_ring(r, ring)))
        {
            place.faces.push(f.clone());
            continue;
        }
        let way = outward(body, f.index, found.at)?;
        out.push((PrintPlace { sub: 0, at: found.at, out: way, faces: vec![f.clone()] }, found.ring));
    }
    Some(out.into_iter().map(|(p, _)| p).collect())
}

/// A place for each round, the faces of one axis that meet along an edge as one.
fn rounds(s: &Session, faces: &[PrintFace]) -> Option<Vec<PrintPlace>> {
    let st = s.world_state().ok()?;
    let mut groups: Vec<Vec<&PrintFace>> = Vec::new();
    for f in faces {
        let body = &st.body(&f.body)?.body;
        let (origin, axis) = axis_of(body, f.index)?;
        let topology = body.topology();
        let loops = topology.face_edge_loops(f.index)?;
        let beside: Vec<usize> = loops.iter().flatten().filter_map(|(e, _)| usize::try_from(*e).ok()).flat_map(|e| topology.edge_faces(e)).collect();
        let one = |g: &&PrintFace| {
            g.body == f.body
                && beside.contains(&g.index)
                && axis_of(body, g.index).is_some_and(|(o, a)| along([0.0; 3], a, axis).abs() >= PARALLEL && off_line(o, origin, axis) <= SAME_MM)
        };
        // A face between two already apart joins them.
        let (mut joined, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut groups).into_iter().partition(|g| g.iter().any(one));
        let mut group: Vec<&PrintFace> = joined.drain(..).flatten().collect();
        group.push(f);
        groups = rest;
        groups.push(group);
    }
    groups.into_iter().map(|g| round_place(&st, g)).collect()
}

/// Where a round's tag goes: on its rim, facing the way it is seen end on (the upper end of two);
/// a round with no rim faces out of the material.
fn round_place(st: &solidcraft_doc::ModelState, group: Vec<&PrintFace>) -> Option<PrintPlace> {
    let first = group.first()?;
    let body = &st.body(&first.body)?.body;
    let (_, axis) = axis_of(body, first.index)?;
    let edges: Vec<_> = group.iter().flat_map(|f| edges_of(body, f.index)).collect();
    let run = |p: [f64; 3]| along([0.0; 3], axis, p);
    let (lo, hi) = edges.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (p, _)| (lo.min(run(*p)), hi.max(run(*p))));
    let up = |n: [f64; 3]| {
        let sign = [n[2], n[0], n[1]].into_iter().find(|v| v.abs() > 1e-9).unwrap_or(1.0);
        if sign > 0.0 { n } else { turned(n) }
    };
    let way = up(axis);
    let end = if along([0.0; 3], way, axis) > 0.0 { hi } else { lo };
    let ends_on = |n: &[f64; 3]| along([0.0; 3], *n, axis).abs() >= PARALLEL;
    let rim = edges.iter().find(|(p, round)| (run(*p) - end).abs() <= SAME_MM && round.as_ref().is_some_and(|(_, n)| ends_on(n)));
    let (at, out) = match rim {
        Some((at, _)) if hi - lo > SAME_MM => (*at, way),
        _ => {
            let at = edges.first()?.0;
            (at, outward(body, first.index, at)?)
        }
    };
    Some(PrintPlace { sub: 0, at, out, faces: group.into_iter().cloned().collect() })
}
