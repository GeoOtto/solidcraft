//! Casting and weldment stock (George, 2026-12-22): "take the model and delete holes and extrude
//! faces to make them like what I measure in real life". A copy of the part is changed to match
//! the casting as it was measured, and the setup takes the copy as its stock; the part itself
//! never changes.
//!
//! Every change is ordinary features on the copy, kept together in one timeline folder named in
//! words ("Moved face, 0.140 in added"). The form's list is read back from those folders
//! ([`changes`]), so a design saves nothing new, and what is done in the timeline shows in the
//! form.
//!
//! A face is moved by adding or cutting only the material between where it is and where it goes
//! (an extrude of a flat face, a thickened copy of a round one). `solid.offset_face` rebuilds the
//! faces round the moved one as well, which fails on castings with fillets, so it is only asked
//! where the walls lean and material comes off.

use cad_geom::vec_geom::Vec3Geom;
use solidcraft_doc::appearance::{FaceLook, Look};
use solidcraft_doc::display_units::{length_number, unit_scale};
use solidcraft_doc::ids::ObjectId;
use solidcraft_doc::manufacture::model::{Setup, Stock};
use solidcraft_doc::persistent_name::made_by;
use solidcraft_doc::{Feature, FeatureKind, ModelBody, ModelState};
use solidcraft_kernel::probe::probe;
use solidcraft_kernel::{FaceSurface, axes, face_surface};
use solidcraft_kernel_api::Vec3;

use serde_json::{Value, json};

use super::CommandSpec;
use super::manufacture_casting_feature::{FeatureMap, plugs};
use super::manufacture_toolpath::{RefKind, format_geometry_ref, locate, parse_geometry_ref};
use crate::params::{bad, string_list};
use crate::schema::manufacture_casting::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const COPY: TypedContract<CopyPartParams> = TypedContract::new();
const FILL: TypedContract<FillHolesParams> = TypedContract::new();
const MOVE: TypedContract<MoveFaceParams> = TypedContract::new();
const SIZE: TypedContract<FaceSizeParams> = TypedContract::new();
const CHANGES: TypedContract<CastingChangesParams> = TypedContract::new();
const UNDO: TypedContract<UndoChangeParams> = TypedContract::new();

/// The most faces one change takes.
const MAX_FACES: usize = 1000;
/// Two axes are one within this, mm.
const SAME_AXIS: f64 = 1e-4;
/// Two directions are one when their cosine is within this of 1.
const SAME_DIRECTION: f64 = 1e-9;
/// Two diameters are one size within this, mm.
const SAME_SIZE: f64 = 1e-3;
/// A move smaller than this is no move, mm.
const NO_MOVE: f64 = 1e-6;
/// Why a hole or slot stays, in the shop's words.
const NOT_CLOSED: &str = "the faces around it can't be extended over the opening. If another hole or slot breaks into it, remove that one first";
const OWN_SHAPE: &str = "Nothing was changed: that face is part of the casting's own shape, not a hole, slot, pocket or notch. To take it out anyway, pick its faces yourself";
/// The least the part stands out of the casting that is said, mm (half a thousandth of an inch).
const SHORT: f64 = 0.0127;

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.stock.copy_part", "Copy Part for Casting Stock", crate::checked!("cam.stock.copy_part", copy_part))
        .begins_edit()
        .icon("cam_stock")
        .contract(&COPY)
        .output(output_schema_for::<CopyPart>)
        .params("bodies: [the part's bodies] → bodies: [the copies, lying on the part, in one new component, both named for the part], to change until they match the casting or weldment as measured, then give a setup as its stock body. The part never changes. One undo step"),
    CommandSpec::new("cam.stock.fill_holes", "Remove Feature of Casting Stock", crate::checked!("cam.stock.fill_holes", fill_holes))
        .begins_edit()
        .icon("cam_stock")
        .contract(&FILL)
        .output(output_schema_for::<CastingChanged>)
        .params("faces: [\"<copy>::<face name>\"] any face of each hole, slot, pocket or notch (the whole of it goes, with its chamfer and floor), or a face of its own to delete; just_these?: bool (false; true: only the faces given, together); same_size?: bool (false: every hole of the same diameter too) → change, name, notes?. One undo step"),
    CommandSpec::new("cam.stock.move_face", "Move Face of Casting Stock", crate::checked!("cam.stock.move_face", move_face))
        .begins_edit()
        .icon("cam_stock")
        .contract(&MOVE)
        .output(output_schema_for::<CastingChanged>)
        .params("faces: [\"<copy>::<face name>\"] flat faces, or a hole's or boss's wall; extra: mm added on the faces (negative: taken off) | size: mm as measured, a diameter, or with from: \"<body>::<face name>\" one flat face's distance from it → change, name, notes?. One undo step"),
    CommandSpec::new("cam.stock.face_size", "Size of Casting Stock Face", crate::checked!("cam.stock.face_size", face_size))
        .icon("cam_stock")
        .contract(&SIZE)
        .output(output_schema_for::<FaceSize>)
        .noundo()
        .read_only()
        .doc_only()
        .params("face: \"<copy>::<face name>\"; from?: what a flat face is measured from (default: the far side of the body) → kind (flat|hole|boss|other), size (mm: a diameter, or the distance from `from`), from"),
    CommandSpec::new("cam.stock.changes", "Casting Stock Changes", crate::checked!("cam.stock.changes", changes))
        .icon("cam_stock")
        .contract(&CHANGES)
        .output(output_schema_for::<CastingChanges>)
        .noundo()
        .read_only()
        .doc_only()
        .params("bodies: [copies] → copies: bool (each is a copy of another body), part: [the bodies copied], changes: [{change, name, error?}] in the order made"),
    CommandSpec::new("cam.stock.undo_change", "Take Back Casting Stock Change", crate::checked!("cam.stock.undo_change", undo_change))
        .begins_edit()
        .icon("cam_stock")
        .contract(&UNDO)
        .output(output_schema_for::<UndoneChanges>)
        .params("changes: [ids from cam.stock.changes] → removed, failing? (later changes that no longer work without them). One undo step"),
];

// ---------------------------------------------------------------------------------------------
// Shared pieces

/// A design to work in, whose steps come back as one undo step. What is made of `body` goes in its
/// own component, whichever is active; with no body, in the design itself.
fn workbench(s: &Session, body: Option<&str>, cmd: &str) -> Result<Session> {
    if s.doc.marker.is_some() {
        return Err(bad(cmd, "the timeline is rolled back: move its marker to the end first"));
    }
    let owner = body.and_then(|b| s.model.state().body(b).map(|b| s.doc.model_body_component(b))).unwrap_or(0);
    let mut scratch = s.scratch();
    scratch.active_component = owner;
    scratch.active_occurrence_path = (owner != 0).then(|| s.doc.first_path(owner));
    Ok(scratch)
}

/// Refuses a change that leaves the copy with a face the kernel can't use: it would still draw,
/// but nothing could measure or cut it again, so neither a setup nor a later change would take it
/// (George's big bore, 2026-12-24).
fn sound(scratch: &Session, body: &str, cmd: &str) -> Result<()> {
    let st = scratch.model.state();
    match st.body(body).map(|b| b.body.exact_bounds()) {
        Some(Err(e)) => {
            log::warn!("{cmd}: {body} would be left damaged: {e}");
            Err(bad(cmd, "Nothing was changed: it would leave a damaged face on the copy"))
        }
        _ => Ok(()),
    }
}

/// Takes the work back into the design as one undo step.
fn accept(s: &mut Session, mut scratch: Session) -> Result<()> {
    scratch.undo.clear();
    scratch.active_component = s.active_component;
    scratch.active_occurrence_path = s.active_occurrence_path.clone();
    scratch.clear_selection();
    s.accept_computed(scratch)
}

/// A length as typed, "0.14 in".
fn typed(units: &str, mm: f64) -> String {
    let (scale, unit) = unit_scale(units);
    // Nine places are far below any size here and drop what the unit's division leaves behind.
    let v = (mm * scale * 1e9).round() / 1e9;
    format!("{v} {unit}")
}

/// A length in words, "0.140 in".
fn words(units: &str, mm: f64) -> String {
    format!("{} {}", number(units, mm), unit_scale(units).1)
}

fn number(units: &str, mm: f64) -> String {
    length_number(mm, units, 3)
}

/// One picked face: where to click it again, and what it is.
struct Picked {
    body: String,
    name: String,
    index: usize,
    /// On the face, clear of its edges, so it still finds the face after others have moved.
    point: Vec3,
    surface: Option<FaceSurface>,
}

fn pick(st: &ModelState, reference: &str, cmd: &str) -> Result<Picked> {
    if parse_geometry_ref(reference).0.is_none() {
        return Err(bad(cmd, format!("`{reference}` does not say which body it is on")));
    }
    let (b, index) = locate(st, &[], reference, RefKind::Face).map_err(|e| bad(cmd, e))?;
    face_of(st, b, index).ok_or_else(|| bad(cmd, format!("`{reference}` has no surface to pick")))
}

fn face_of(st: &ModelState, b: &ModelBody, index: usize) -> Option<Picked> {
    let names = solidcraft_doc::naming::face_names(b);
    let name = names.get(index)?;
    let point = solidcraft_doc::naming::named_face_point(st, Some(&b.name), name).ok()?;
    Some(Picked { body: b.name.clone(), name: name.to_string(), index, point, surface: face_surface(&b.body, index) })
}

/// The picked faces, all on one body.
fn picks(st: &ModelState, faces: &[String], cmd: &str) -> Result<Vec<Picked>> {
    if faces.is_empty() || faces.len() > MAX_FACES {
        return Err(bad(cmd, format!("click 1 to {MAX_FACES} faces")));
    }
    let mut out: Vec<Picked> = Vec::with_capacity(faces.len());
    for f in faces {
        let p = pick(st, f, cmd)?;
        if out.first().is_some_and(|q| q.body != p.body) {
            return Err(bad(cmd, "the faces are on different bodies: change one body at a time"));
        }
        if out.iter().all(|q| q.index != p.index) {
            out.push(p);
        }
    }
    Ok(out)
}

/// A copy that these commands may change, never the part.
fn check_copy(s: &Session, body: &str, cmd: &str) -> Result<()> {
    match copied_from(s, body) {
        Some(_) => Ok(()),
        None => Err(bad(cmd, format!("{body} is not a copy made for the stock: copy the part first, so the part itself stays as it is"))),
    }
}

/// The body `body` is a copy of, when it was made as a copy.
fn copied_from(s: &Session, body: &str) -> Option<String> {
    let st = s.model.state();
    let made_by = st.body(body)?.feature;
    let f = s.doc.feature(made_by)?;
    let FeatureKind::Move { bodies, copy: true, .. } = &f.kind else { return None };
    let i = f.body_names.iter().position(|n| n == body);
    i.and_then(|i| bodies.get(i)).or_else(|| bodies.first()).map(|b| b.to_string())
}

/// Whether the metal is outside this round face (a hole) rather than inside it (a boss).
fn is_hole(b: &ModelBody, face: usize, on: Vec3, origin: Vec3, axis: Vec3) -> Option<bool> {
    Some(faces_axis(b.body.face_normal_at(face, on).ok().flatten()?, on, origin, axis))
}

/// Whether the way out of the metal, `n`, at `on` is toward the axis: the inside of a hole.
fn faces_axis(n: Vec3, on: Vec3, origin: Vec3, axis: Vec3) -> bool {
    let d = on - origin;
    n.dot(d - axis * d.dot(axis)) < 0.0
}

fn on_axis(p: Vec3, origin: Vec3, axis: Vec3) -> bool {
    let d = p - origin;
    (d - axis * d.dot(axis)).length() <= SAME_AXIS
}

fn along(a: Vec3, b: Vec3) -> bool {
    a.dot(b).abs() >= 1.0 - SAME_DIRECTION
}

/// Gives the faces made since `before` the color most of the casting's own faces wear. A model that
/// comes in with a color on every face has none for a new one, which would then be drawn in the
/// app's dark gray and look like an open hole.
fn wear_its_color(scratch: &mut Session, before: &std::collections::BTreeSet<u64>, body: &str) {
    let mut fresh = Vec::new();
    {
        let st = scratch.model.state();
        let Some(b) = st.body(body) else { return };
        let worn = scratch.doc.face_colors(b);
        let mut counted: Vec<(&Look, usize)> = Vec::new();
        for (_, look) in &worn {
            match counted.iter_mut().find(|(l, _)| *l == look) {
                Some((_, n)) => *n += 1,
                None => counted.push((look, 1)),
            }
        }
        let Some((look, n)) = counted.into_iter().max_by_key(|(_, n)| *n) else { return };
        let bare: Vec<usize> = (0..b.body.face_count()).filter(|f| !worn.iter().any(|(w, _)| w == f)).collect();
        let names = solidcraft_doc::naming::face_names(b);
        let is_new = |f: &usize| names.get(*f).and_then(|n| made_by(n)).is_some_and(|id| !before.contains(&id));
        // Where most faces go by the body's own color, a new face has the right one already.
        if n < bare.iter().filter(|f| !is_new(f)).count() {
            return;
        }
        for face in bare.into_iter().filter(is_new).filter_map(|f| face_of(&st, b, f)) {
            fresh.push(FaceLook {
                body: b.definition_name().to_string(),
                point: face.point,
                look: look.clone(),
                name: Some(face.name),
                strict_name: false,
                certificate: None,
            });
        }
    }
    scratch.doc_mut().appearances.faces.extend(fresh);
}

/// Puts the features made since `before` in one folder named in words, and answers with it.
fn folder(scratch: &mut Session, before: &std::collections::BTreeSet<u64>, name: &str, notes: Vec<String>, cmd: &str) -> Result<CastingChanged> {
    let made: Vec<u64> = scratch.doc.features.iter().map(|f| f.id).filter(|id| !before.contains(id)).collect();
    let reply = scratch.execute("timeline.group", &json!({"name": name, "features": made}))?;
    let change = reply.get("group").and_then(ObjectId::from_json).ok_or_else(|| bad(cmd, "the change could not be kept in the timeline"))?;
    Ok(CastingChanged { change, name: name.to_string(), notes })
}

fn feature_ids(s: &Session) -> std::collections::BTreeSet<u64> {
    s.doc.features.iter().map(|f| f.id).collect()
}

fn reply(cmd: &str, out: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(out).map_err(|e| bad(cmd, e.to_string()))
}

// ---------------------------------------------------------------------------------------------
// The copy

/// What the part `body` belongs to is called: its component, the file it was imported from, or the
/// design's own file, before the body's name, which can be that of a hole in it (George's
/// "M4 Clearance Hole1").
fn part_name(s: &Session, body: &str) -> String {
    let st = s.model.state();
    let in_model = st.body(body);
    let owner = in_model.map_or(0, |b| s.doc.model_body_component(b));
    let component = s.doc.components.iter().find(|c| owner != 0 && c.id == owner).map(|c| c.name.trim().to_string());
    let stem = |path: &str| super::file::import::file_stem_name(std::path::Path::new(path));
    let imported = || match &s.doc.feature(in_model?.feature)?.kind {
        FeatureKind::Import { file, .. } => stem(file),
        _ => None,
    };
    let design = || s.path.as_deref().and_then(stem);
    component.filter(|n| !n.is_empty()).or_else(imported).or_else(design).unwrap_or_else(|| body.to_string())
}

fn copy_part(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.stock.copy_part";
    let r: CopyPartParams = crate::schema::read(CMD, p)?;
    if r.bodies.is_empty() {
        return Err(bad(CMD, "pick the part first"));
    }
    let mut scratch = workbench(s, None, CMD)?;
    // One component for the casting, named for the part, holding a copy of each of its bodies
    // (George, 2026-12-24: "i want the pieces I make in the setup to be components, not bodies").
    let part = part_name(s, r.bodies.first().map_or("", String::as_str));
    let base = format!("{part} casting");
    let taken = |n: &str| scratch.doc.components.iter().any(|c| c.name == n);
    let name = if taken(&base) { solidcraft_doc::copy_name(&base, taken) } else { base };
    let component = scratch.execute("component.create", &json!({"name": name, "parent": 0, "activate": false, "grounded": true}))?["component"].clone();
    let made = scratch.execute("component.copy_bodies", &json!({"bodies": r.bodies, "component": component}))?;
    let mut copies = string_list(CMD, &made, "bodies")?;
    for copy in &mut copies {
        let base = format!("{part} casting");
        let name = {
            let st = scratch.model.state();
            if st.body(&base).is_none() { base } else { solidcraft_doc::copy_name(&base, |n| st.body(n).is_some()) }
        };
        scratch.execute("body.rename", &json!({"body": copy, "name": name}))?;
        *copy = name;
    }
    accept(s, scratch)?;
    reply(CMD, CopyPart { bodies: copies })
}

// ---------------------------------------------------------------------------------------------
// Holes

/// A hole wall's axis and radius, when `face` is one.
pub(super) fn hole_wall(st: &ModelState, b: &ModelBody, face: usize) -> Option<(Vec3, Vec3, f64)> {
    let Some(FaceSurface::Cylinder { origin, axis, radius }) = face_surface(&b.body, face) else { return None };
    let on = face_of(st, b, face)?.point;
    is_hole(b, face, on, origin, axis.vec())?.then_some((origin, axis.vec(), radius))
}

/// The whole hole that the wall `start` belongs to: the walls round its axis no wider than it that
/// touch each other, their chamfers and drill points, and the flat bottoms and steps that nothing
/// but the hole borders. A wider counterbore above stays: clicking that one takes both.
fn whole_hole(st: &ModelState, b: &ModelBody, start: usize, origin: Vec3, axis: Vec3, radius: f64) -> Vec<usize> {
    let belongs = |f: usize| match face_surface(&b.body, f) {
        Some(FaceSurface::Cylinder { origin: o, axis: a, radius: r }) => {
            along(a.vec(), axis) && on_axis(o, origin, axis) && r <= radius + SAME_SIZE && hole_wall(st, b, f).is_some()
        }
        Some(FaceSurface::Cone { apex, axis: a, .. }) => {
            along(a.vec(), axis)
                && on_axis(apex, origin, axis)
                && face_of(st, b, f).and_then(|p| is_hole(b, f, p.point, apex, a.vec())).unwrap_or(false)
                // A cone up to a wider bore is that bore's bottom.
                && !axes::face_neighbours(&b.body, f).into_iter().any(|n| {
                    matches!(face_surface(&b.body, n), Some(FaceSurface::Cylinder { origin: o, axis: a, radius: r })
                        if along(a.vec(), axis) && on_axis(o, origin, axis) && r > radius + SAME_SIZE)
                })
        }
        Some(FaceSurface::Torus { center, axis: a, major, .. }) => {
            along(a.vec(), axis) && on_axis(center, origin, axis) && major <= radius + SAME_SIZE
        }
        Some(FaceSurface::Sphere { center, radius: r }) => on_axis(center, origin, axis) && r <= radius + SAME_SIZE,
        _ => false,
    };
    let mut out = vec![start];
    let mut next = 0;
    while let Some(&f) = out.get(next) {
        next += 1;
        for n in axes::face_neighbours(&b.body, f) {
            if out.contains(&n) {
                continue;
            }
            let flat_bottom = matches!(face_surface(&b.body, n), Some(FaceSurface::Plane { normal, .. }) if along(normal.vec(), axis))
                && axes::face_neighbours(&b.body, n).into_iter().all(|m| out.contains(&m) || belongs(m));
            if flat_bottom || belongs(n) {
                out.push(n);
            }
        }
    }
    out
}

/// Whether a face square to `axis`, or a cone or round about it, was clicked: a hole's floor or tip.
fn faces_along(clicked: Option<FaceSurface>, axis: Vec3) -> bool {
    match clicked {
        Some(FaceSurface::Plane { normal: way, .. } | FaceSurface::Cone { axis: way, .. } | FaceSurface::Torus { axis: way, .. }) => along(way.vec(), axis),
        Some(FaceSurface::Sphere { .. }) => true,
        _ => false,
    }
}

/// What is deleted together: a whole hole with its diameter, or the other faces picked.
struct Gone {
    faces: Vec<usize>,
    diameter: Option<f64>,
    /// A hole's axis: a point on it, and its way.
    axis: Option<(Vec3, Vec3)>,
}

/// What is said of a hole that was plugged because it could not be closed exactly (George,
/// 2026-12-24: never smaller than the real casting without saying so).
const PLUGGED: &str = "a solid plug, not exact: it can stand proud at a rounded or slanted edge, or be a little short where the hole opens through a bulging face, and it also fills whatever else opened into the hole";

/// The whole hole of the wall `start`, round `axis` through `origin`.
fn hole(st: &ModelState, b: &ModelBody, (start, origin, axis, radius): (usize, Vec3, Vec3, f64)) -> Gone {
    Gone { faces: whole_hole(st, b, start, origin, axis, radius), diameter: Some(2.0 * radius), axis: Some((origin, axis)) }
}

/// [`plug`], leaving the copy as it was where that can't be done.
fn plug_or_leave(scratch: &mut Session, body: &str, b: &ModelBody, gone: &Gone) -> bool {
    let mut on = scratch.scratch();
    on.active_component = scratch.active_component;
    on.active_occurrence_path = scratch.active_occurrence_path.clone();
    let made = plug(&mut on, body, b, gone).is_some();
    if made {
        *scratch = on;
    }
    made
}

/// Fills a hole that can't be closed with solid cylinders, joined to the copy.
fn plug(scratch: &mut Session, body: &str, b: &ModelBody, gone: &Gone) -> Option<()> {
    let (origin, axis) = gone.axis?;
    for p in plugs(&b.body, &gone.faces, origin, axis)? {
        let mm = |v: f64| format!("{v} mm");
        let base = [p.base.x, p.base.y, p.base.z].map(mm);
        let solid = json!({"radius": mm(p.radius), "height": mm(p.height), "base": base, "axis": [axis.x, axis.y, axis.z], "operation": "join", "targets": [body]});
        if let Err(e) = scratch.execute("solid.cylinder", &solid) {
            log::warn!("cam.stock.fill_holes: {body}: plug: {e}");
            return None;
        }
    }
    Some(())
}

/// The hole, slot, pocket or notch that face `clicked` is on, whole; `None` when it is on none.
fn feature_of(st: &ModelState, b: &ModelBody, map: &FeatureMap, clicked: usize) -> Option<Gone> {
    if map.is_own_shape(clicked) {
        return None;
    }
    let feature = map.feature(clicked);
    // A pocket's rounded corner is no hole; a hole clicked on its floor, or on the chamfer at its
    // mouth, is one.
    let pocket = feature.iter().any(|f| map.is_corner(*f) && hole_wall(st, b, *f).is_some());
    let wall = |f: usize| hole_wall(st, b, f).filter(|_| !pocket).map(|(origin, axis, radius)| (f, origin, axis, radius));
    let surface = face_surface(&b.body, clicked);
    let along_it = || {
        let near = axes::face_neighbours(&b.body, clicked);
        feature.iter().copied().chain(near).filter_map(wall).filter(|w| faces_along(surface, w.2)).max_by(|a, b| a.3.total_cmp(&b.3))
    };
    // A flat face outside a hole faces along it too, and is not of it.
    let on_it = || along_it().map(|w| hole(st, b, w)).filter(|g| g.faces.contains(&clicked));
    if let Some(found) = wall(clicked).map(|w| hole(st, b, w)).or_else(on_it) {
        return Some(found);
    }
    (feature.len() > 1).then_some(Gone { faces: feature, diameter: None, axis: None })
}

/// Reads how the faces of the copy `body` join up, to ask [`feature_faces`] of. The window has it
/// run on another thread: a casting of 183 faces took .4 s in a debug build.
pub fn feature_map(s: &Session, body: &str) -> Option<impl FnOnce() -> FeatureMap + Send + 'static + use<>> {
    let solid = s.model.state().body(body)?.body.clone();
    Some(move || FeatureMap::of(&solid))
}

/// The faces that go when face `face` of the copy `body` is clicked with "Remove a Feature", for
/// lighting them up under the pointer; just `face` when it is on no feature.
pub fn feature_faces(s: &Session, map: &FeatureMap, body: &str, face: usize) -> Vec<usize> {
    let st = s.model.state();
    st.body(body).and_then(|b| feature_of(&st, b, map, face)).map_or_else(|| vec![face], |g| g.faces)
}

fn fill_holes(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.stock.fill_holes";
    let r: FillHolesParams = crate::schema::read(CMD, p)?;
    let units = r.units.clone().unwrap_or_else(|| s.doc.units.clone());
    let st = s.model.state();
    let picked = picks(&st, &r.faces, CMD)?;
    let body = picked.first().map(|p| p.body.clone()).ok_or_else(|| bad(CMD, "click a hole"))?;
    check_copy(s, &body, CMD)?;
    let b = st.body(&body).ok_or_else(|| bad(CMD, format!("{body} is no longer in the design")))?;

    let map = (!r.just_these).then(|| FeatureMap::of(&b.body));
    let mut gone: Vec<Gone> = Vec::new();
    let mut others = Vec::new();
    let mut sizes: Vec<f64> = Vec::new();
    let taken = |gone: &[Gone], f: usize| gone.iter().any(|g| g.faces.contains(&f));
    for p in &picked {
        if taken(&gone, p.index) {
            continue;
        }
        let Some(map) = &map else {
            others.push(p.index);
            continue;
        };
        match feature_of(&st, b, map, p.index) {
            Some(mut found) => {
                found.faces.retain(|f| !taken(&gone, *f));
                sizes.extend(found.diameter.map(|d| 0.5 * d));
                gone.push(found);
            }
            // Taking a face off a web of ribs and rounds runs for minutes and closes nothing.
            None if map.is_own_shape(p.index) || map.runs_on(p.index) => return Err(bad(CMD, OWN_SHAPE)),
            None => others.push(p.index),
        }
    }
    if r.same_size {
        for f in 0..b.body.face_count() {
            if taken(&gone, f) {
                continue;
            }
            if let Some((origin, axis, radius)) = hole_wall(&st, b, f)
                && sizes.iter().any(|r| (r - radius).abs() <= SAME_SIZE)
            {
                gone.push(hole(&st, b, (f, origin, axis, radius)));
            }
        }
    }
    others.retain(|f| !taken(&gone, *f));
    if !others.is_empty() {
        gone.push(Gone { faces: others, diameter: None, axis: None });
    }
    // Clicked as points: a face keeps its place while others go, not always its name.
    let at = |faces: &[usize]| -> Vec<[f64; 3]> { faces.iter().filter_map(|f| face_of(&st, b, *f)).map(|p| [p.point.x, p.point.y, p.point.z]).collect() };
    let sets: Vec<(Vec<[f64; 3]>, Option<f64>)> = gone.iter().map(|g| (at(&g.faces), g.diameter)).collect();
    // A lone face clicked is tried as it is, once: more would take faces nobody pointed at.
    let whole = |g: &Gone| g.diameter.is_some() || g.faces.len() > 1;
    // The feature with what breaks into it, then with what breaks into that.
    let wider = |faces: &[usize]| -> Vec<Vec<usize>> {
        let more = |f: &[usize]| map.as_ref().and_then(|m| m.with_what_breaks_in(f));
        let first = more(faces);
        let second = first.as_deref().and_then(more);
        first.into_iter().chain(second).collect()
    };

    let mut scratch = workbench(s, Some(&body), CMD)?;
    let before = feature_ids(&scratch);
    let all: Vec<[f64; 3]> = sets.iter().flat_map(|(p, _)| p.iter().copied()).collect();
    let mut left: Vec<String> = Vec::new();
    let mut filled: Vec<Option<f64>> = Vec::new();
    let mut plugged: Vec<f64> = Vec::new();
    match scratch.execute("face.delete", &json!({"faces": all, "body": body})) {
        Ok(_) => filled.extend(sets.iter().map(|(_, d)| *d)),
        // One that cannot close does not keep the others from going.
        Err(first) => {
            for ((points, diameter), one) in sets.iter().zip(&gone) {
                if sets.len() > 1 && scratch.execute("face.delete", &json!({"faces": points, "body": body})).is_ok() {
                    filled.push(*diameter);
                } else if let Some(all) = whole(one)
                    .then(|| wider(&one.faces).into_iter().find(|w| scratch.execute("face.delete", &json!({"faces": at(w), "body": body})).is_ok()))
                    .flatten()
                {
                    filled.push(*diameter);
                    // A hole among them is named below with whatever else is gone.
                    if !all.iter().any(|f| !one.faces.contains(f) && hole_wall(&st, b, *f).is_some()) {
                        push_once(&mut left, &closed_along(&units, Vec::new()));
                    }
                } else if (whole(one) || r.just_these)
                    && scratch.execute("face.delete", &json!({"faces": points, "body": body, "grow": true})).is_ok()
                {
                    filled.push(*diameter);
                    push_once(&mut left, "faces beside the one you clicked had to go too, to close the gap: look it over");
                } else if let Some(d) = diameter.filter(|_| plug_or_leave(&mut scratch, &body, b, one)) {
                    plugged.push(d);
                    push_once(&mut left, PLUGGED);
                } else {
                    left.push(match diameter {
                        Some(d) => format!("a {} hole could not be filled: {NOT_CLOSED}", words(&units, *d)),
                        None => format!("a shape could not be closed: {NOT_CLOSED}"),
                    });
                }
            }
            if filled.is_empty() && plugged.is_empty() {
                // The kernel's own words are for the log: they speak of a timeline an import has not.
                log::warn!("{CMD}: {body}: {first}");
                return Err(bad(CMD, format!("Nothing was changed: {NOT_CLOSED}")));
            }
        }
    }
    sound(&scratch, &body, CMD)?;
    let lost = gone_along(&st, b, &scratch, &gone, map.as_ref());
    if !lost.is_empty() {
        left.insert(0, closed_along(&units, lost));
    }
    let name = fill_name(&units, &filled, &plugged);
    wear_its_color(&mut scratch, &before, &body);
    let out = folder(&mut scratch, &before, &name, left, CMD)?;
    accept(s, scratch)?;
    reply(CMD, out)
}

/// The diameters of the holes that nobody clicked and that are gone from the copy all the same,
/// whichever way it was closed: one that ends in what was closed, or opens into it. Read off the
/// copy before and after. A pocket's round corners are no holes.
fn gone_along(st: &ModelState, b: &ModelBody, scratch: &Session, gone: &[Gone], map: Option<&FeatureMap>) -> Vec<f64> {
    let after = scratch.model.state();
    let Some(now) = after.body(&b.name) else { return Vec::new() };
    let same = |x: &(Vec3, Vec3, f64), y: &(Vec3, Vec3, f64)| along(x.1, y.1) && on_axis(x.0, y.0, y.1) && (x.2 - y.2).abs() <= SAME_SIZE;
    let left: Vec<(Vec3, Vec3, f64)> = (0..now.body.face_count()).filter_map(|f| hole_wall(&after, now, f)).collect();
    // A hole clicked goes with its own steps, not with another in line with it (a clevis's far
    // ear); of anything else clicked, only the faces picked one by one.
    let clicked = |f: usize| gone.iter().any(|g| (g.axis.is_some() || map.is_none()) && g.faces.contains(&f));
    let mut out: Vec<(Vec3, Vec3, f64)> = Vec::new();
    for f in 0..b.body.face_count() {
        if map.is_some_and(|m| m.is_corner(f)) {
            continue;
        }
        let Some(wall) = hole_wall(st, b, f) else { continue };
        if !clicked(f) && !left.iter().chain(&out).any(|w| same(w, &wall)) {
            out.push(wall);
        }
    }
    out.into_iter().map(|w| 2.0 * w.2).collect()
}

/// Says what else went with a hole that could not be closed alone: the holes' sizes, largest first.
fn closed_along(units: &str, mut holes: Vec<f64>) -> String {
    holes.sort_by(|a, b| b.total_cmp(a));
    holes.dedup_by(|a, b| (*a - *b).abs() <= 2.0 * SAME_SIZE);
    let sizes: Vec<String> = holes.iter().map(|d| words(units, *d)).collect();
    match sizes.as_slice() {
        [] => "a notch that opens into it was closed with it: look it over".to_string(),
        [one] => format!("a {one} hole that opens into it was closed with it: look it over"),
        many => format!("what opens into it was closed with it, holes of {}: look it over", many.join(", ")),
    }
}

fn fill_name(units: &str, filled: &[Option<f64>], plugged: &[f64]) -> String {
    let plugs = match plugged {
        [] => None,
        [d] => Some(format!("Plugged {} hole, not exact", words(units, *d))),
        many => Some(format!("Plugged {} holes, not exact", many.len())),
    };
    match plugs {
        Some(plugs) if filled.is_empty() => plugs,
        Some(plugs) => format!("{}. {plugs}", closed_name(units, filled)),
        None => closed_name(units, filled),
    }
}

fn closed_name(units: &str, filled: &[Option<f64>]) -> String {
    let holes: Vec<f64> = filled.iter().filter_map(|d| *d).collect();
    let one_size = holes.first().filter(|d| holes.iter().all(|e| (*d - e).abs() <= 2.0 * SAME_SIZE));
    match (holes.len(), one_size) {
        (0, _) if filled.len() == 1 => "Removed a feature".to_string(),
        (0, _) => format!("Removed {} features", filled.len()),
        (1, Some(d)) => format!("Filled {} hole", words(units, *d)),
        (n, Some(d)) => format!("Filled {n} holes, {}", words(units, *d)),
        (n, None) => format!("Filled {n} holes"),
    }
}

// ---------------------------------------------------------------------------------------------
// Moving a face

/// How far the flat face `n`, `q` is from what `from` is, along its own normal: positive when the
/// face looks away from it. `None` when the two are not parallel.
fn distance_from(n: Vec3, q: Vec3, from: Option<FaceSurface>) -> Option<f64> {
    match from? {
        FaceSurface::Plane { normal, point } if along(normal.vec(), n) => Some((q - point).dot(n)),
        FaceSurface::Cylinder { origin, axis, .. } if axis.vec().dot(n).abs() <= 1e-6 => Some((q - origin).dot(n)),
        _ => None,
    }
}

/// The material to add on `face` so it measures `size`.
fn extra_for(b: &ModelBody, face: &Picked, size: f64, from: Option<&Picked>, cmd: &str) -> Result<f64> {
    if !(size.is_finite() && size > 0.0) {
        return Err(bad(cmd, "the measured size must be more than zero"));
    }
    match face.surface {
        Some(FaceSurface::Cylinder { origin, axis, radius }) => {
            let hole = is_hole(b, face.index, face.point, origin, axis.vec())
                .ok_or_else(|| bad(cmd, "which side of that wall is metal could not be read"))?;
            Ok(if hole { radius - size / 2.0 } else { size / 2.0 - radius })
        }
        Some(FaceSurface::Plane { normal, point }) => {
            let from = from.ok_or_else(|| bad(cmd, "pick what the face is measured from"))?;
            let d = distance_from(normal.vec(), point, from.surface)
                .ok_or_else(|| bad(cmd, "the face it is measured from is not parallel to it: pick a parallel face, or a hole along it"))?;
            Ok(if d >= 0.0 { size - d } else { -d - size })
        }
        _ => Err(bad(cmd, "that face is neither flat nor round, so it has no one size: type how much extra it has")),
    }
}

/// The same round wall's other pieces, touching it (a bore is often two halves).
fn round_wall(b: &ModelBody, face: usize, origin: Vec3, axis: Vec3, radius: f64) -> Vec<usize> {
    let mut out = vec![face];
    let mut next = 0;
    while let Some(&f) = out.get(next) {
        next += 1;
        for n in axes::face_neighbours(&b.body, f) {
            if !out.contains(&n)
                && matches!(face_surface(&b.body, n), Some(FaceSurface::Cylinder { origin: o, axis: a, radius: r })
                    if along(a.vec(), axis) && on_axis(o, origin, axis) && (r - radius).abs() <= SAME_AXIS)
            {
                out.push(n);
            }
        }
    }
    out
}

fn move_face(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.stock.move_face";
    let r: MoveFaceParams = crate::schema::read(CMD, p)?;
    let units = r.units.clone().unwrap_or_else(|| s.doc.units.clone());
    let st = s.model.state();
    let picked = picks(&st, &r.faces, CMD)?;
    let first = picked.first().ok_or_else(|| bad(CMD, "click a face"))?;
    let body = first.body.clone();
    check_copy(s, &body, CMD)?;
    let b = st.body(&body).ok_or_else(|| bad(CMD, format!("{body} is no longer in the design")))?;
    // One size is one face's: another face beside it is somewhere else. A bore's two halves are one.
    if r.size.is_some() && picked.len() > 1 {
        let one = match first.surface {
            Some(FaceSurface::Cylinder { origin, axis, radius }) => round_wall(b, first.index, origin, axis.vec(), radius),
            _ => vec![first.index],
        };
        if picked.iter().any(|p| !one.contains(&p.index)) {
            return Err(bad(CMD, "a measured size is for one face at a time: move them one by one, or type the extra material they all have"));
        }
    }
    let from = r.from.as_deref().map(|f| pick(&st, f, CMD)).transpose()?;
    let extra = match (r.extra, r.size) {
        (Some(e), None) if e.is_finite() => e,
        (None, Some(size)) => extra_for(b, first, size, from.as_ref(), CMD)?,
        _ => return Err(bad(CMD, "type either the size measured or the extra material")),
    };
    if extra.abs() < NO_MOVE {
        return Err(bad(CMD, "the model already measures that, so there is nothing to move"));
    }

    // Flat faces go together, each round wall with its other half.
    let mut flat: Vec<&Picked> = Vec::new();
    let mut round: Vec<Vec<usize>> = Vec::new();
    for p in &picked {
        match p.surface {
            Some(FaceSurface::Plane { .. }) => flat.push(p),
            _ if round.iter().any(|w| w.contains(&p.index)) => {}
            Some(FaceSurface::Cylinder { origin, axis, radius }) => {
                if radius - extra.abs() < SAME_SIZE && is_hole(b, p.index, p.point, origin, axis.vec()) == Some(extra > 0.0) {
                    return Err(bad(CMD, "that would close it up completely: use Remove a Feature for a hole, or delete the boss"));
                }
                round.push(round_wall(b, p.index, origin, axis.vec(), radius));
            }
            _ => round.push(vec![p.index]),
        }
    }
    let round: Vec<Vec<[f64; 3]>> =
        round.iter().map(|w| w.iter().filter_map(|f| face_of(&st, b, *f)).map(|p| [p.point.x, p.point.y, p.point.z]).collect()).collect();

    let mut scratch = workbench(s, Some(&body), CMD)?;
    let before = feature_ids(&scratch);
    let mut notes = Vec::new();
    for p in &flat {
        move_flat(&mut scratch, b, p, (extra, &typed(&units, extra)), &mut notes, CMD)?;
    }
    for points in &round {
        let copy = scratch
            .execute("surface.offset", &json!({"faces": points, "body": body, "distance": 0.0}))
            .map_err(|e| bad(CMD, format!("that face could not be moved: {e}")))?;
        let skins = string_list(CMD, &copy, "created_bodies")?;
        let operation = if extra > 0.0 { "join" } else { "cut" };
        scratch
            .execute("surface.thicken", &json!({"bodies": skins, "thickness": typed(&units, extra), "operation": operation, "targets": [body]}))
            .map_err(|e| bad(CMD, format!("that face could not be moved that far: {e}")))?;
        // The copied wall has done its work: left in the design it would show and be picked.
        scratch.execute("solid.remove", &json!({"bodies": skins}))?;
    }
    sound(&scratch, &body, CMD)?;
    let name = move_name(&units, b, &picked, extra);
    wear_its_color(&mut scratch, &before, &body);
    let out = folder(&mut scratch, &before, &name, notes, CMD)?;
    accept(s, scratch)?;
    reply(CMD, out)
}

/// Adds or cuts the material between a flat face and where it goes, its sides carried on along
/// the walls beside it.
fn move_flat(scratch: &mut Session, b: &ModelBody, face: &Picked, (extra, distance): (f64, &str), notes: &mut Vec<String>, cmd: &str) -> Result<()> {
    let at = [face.point.x, face.point.y, face.point.z];
    let mut ask = json!({
        "faces": [at],
        "face_body": face.body,
        "distance": distance,
        "operation": if extra > 0.0 { "join" } else { "cut" },
        "targets": [face.body],
    });
    match solidcraft_kernel::walls_draft_to(&b.body, face.index).flatten() {
        Some(lean) if lean.abs() > 1e-9 => {
            // The walls' lean is read going out of the face; a cut goes the other way.
            let taper = if extra > 0.0 { lean } else { -lean };
            ask["taper"] = json!(format!("{} deg", taper.to_degrees()));
        }
        Some(_) => {}
        None if extra < 0.0 => {
            // Walls that lean differently would leave slivers beside a straight cut.
            if scratch.execute("solid.offset_face", &json!({"faces": [at], "distance": distance, "body": face.body})).is_ok() {
                return Ok(());
            }
            push_once(notes, "the walls beside the face are not straight, so a thin edge may be left where it was cut: look it over");
        }
        None => {}
    }
    scratch.execute("solid.extrude", &ask).map(|_| ()).map_err(|e| bad(cmd, format!("that face could not be moved that far: {e}")))
}

fn push_once(notes: &mut Vec<String>, note: &str) {
    if notes.iter().all(|n| n != note) {
        notes.push(note.to_string());
    }
}

fn move_name(units: &str, b: &ModelBody, picked: &[Picked], extra: f64) -> String {
    if let [p] = picked
        && let Some(FaceSurface::Cylinder { origin, axis, radius }) = p.surface
        && let Some(hole) = is_hole(b, p.index, p.point, origin, axis.vec())
    {
        let to = if hole { radius - extra } else { radius + extra };
        let what = if hole { "Hole" } else { "Boss" };
        return format!("{what} {} to {}", number(units, 2.0 * radius), words(units, 2.0 * to));
    }
    let what = if picked.len() == 1 { "Moved face".to_string() } else { format!("Moved {} faces", picked.len()) };
    let how = if extra > 0.0 { "added" } else { "taken off" };
    format!("{what}, {} {how}", words(units, extra.abs()))
}

fn face_size(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.stock.face_size";
    let r: FaceSizeParams = crate::schema::read(CMD, p)?;
    let st = s.model.state();
    let face = pick(&st, &r.face, CMD)?;
    let b = st.body(&face.body).ok_or_else(|| bad(CMD, format!("{} is no longer in the design", face.body)))?;
    let out = match face.surface {
        Some(FaceSurface::Cylinder { origin, axis, radius }) => {
            let hole = is_hole(b, face.index, face.point, origin, axis.vec()).unwrap_or(false);
            FaceSize {
                kind: if hole { "hole" } else { "boss" }.to_string(),
                size: Some(2.0 * radius),
                from: None,
                extra_per_size: Some(if hole { -0.5 } else { 0.5 }),
            }
        }
        Some(FaceSurface::Plane { normal, point }) => {
            let n = normal.vec();
            let (from, size) = match &r.from {
                Some(from) => {
                    let of = pick(&st, from, CMD)?;
                    (Some(from.clone()), distance_from(n, point, of.surface))
                }
                // The far side: the parallel face looking the other way that is farthest behind.
                None => (0..b.body.face_count())
                    .filter(|f| *f != face.index)
                    .filter_map(|f| match face_surface(&b.body, f) {
                        Some(FaceSurface::Plane { normal, point: q }) if normal.vec().dot(n) <= SAME_DIRECTION - 1.0 => Some((f, (point - q).dot(n))),
                        _ => None,
                    })
                    .filter(|(_, d)| *d > 0.0)
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .and_then(|(f, d)| Some((format_geometry_ref(&b.name, &face_of(&st, b, f)?.name), d)))
                    .map_or((None, None), |(f, d)| (Some(f), Some(d))),
            };
            FaceSize { kind: "flat".to_string(), size: size.map(f64::abs), from, extra_per_size: size.map(|d| if d >= 0.0 { 1.0 } else { -1.0 }) }
        }
        _ => FaceSize { kind: "other".to_string(), size: None, from: None, extra_per_size: None },
    };
    reply(CMD, out)
}

// ---------------------------------------------------------------------------------------------
// The list

/// The bodies a feature changes, when it is one of the kinds a change is made of; `Some(empty)`
/// for the helpers a change makes for itself.
fn changed(feature: &Feature) -> Option<Vec<String>> {
    match &feature.kind {
        FeatureKind::DeleteFace { body, .. } => Some(body.iter().map(|b| b.to_string()).collect()),
        FeatureKind::OffsetFace { body, .. } => Some(body.iter().map(|b| b.to_string()).collect()),
        FeatureKind::Extrude { targets, .. } | FeatureKind::Thicken { targets, .. } => Some(targets.iter().map(|b| b.to_string()).collect()),
        // A plug: joined to the bodies it was told to, never to whatever it touches.
        FeatureKind::Cylinder { .. } if !feature.participants.is_empty() => Some(feature.participants.clone()),
        FeatureKind::Sketch { .. } | FeatureKind::SurfaceOffset { .. } | FeatureKind::Remove { .. } => Some(Vec::new()),
        _ => None,
    }
}

fn changes(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.stock.changes";
    let r: CastingChangesParams = crate::schema::read(CMD, p)?;
    let mut out = casting_changes(s, &r.bodies);
    (out.short, out.unchecked) = short_of_part(s, &r.bodies);
    reply(CMD, out)
}

/// Where the parts stand out of their `copies`, and the copies that could not be checked: a casting
/// that measures short leaves nothing to machine there. Each flat or round face of a copy is held
/// against the part's own face there, at one point on it and at one for each of the part's faces
/// it covers (a step lowered to its neighbor's height is one face with it). A face that is still
/// where the part has it is passed over first, so only the faces that were changed cost anything.
pub fn short_of_part(s: &Session, copies: &[String]) -> (Vec<ShortFace>, Vec<String>) {
    let st = s.model.state();
    let (mut out, mut unchecked) = (Vec::new(), Vec::new());
    for copy in copies {
        let Some((part, copy)) = copied_from(s, copy).and_then(|p| Some((st.body(&p)?, st.body(copy)?))) else { continue };
        let faces = round_and_flat(part, copy);
        match faces.as_ref().map_err(ToString::to_string).and_then(|f| out_past(part, f).map_err(|e| e.to_string())) {
            Ok(found) => {
                let mut said: Vec<ShortFace> = Vec::new();
                for short in found.into_iter().filter_map(|f| short_face(part, copy, f)) {
                    if said.iter().all(|x| x.face != short.face || (x.by - short.by).abs() > NO_MOVE) {
                        said.push(short);
                    }
                }
                out.extend(said);
            }
            Err(e) => {
                log::warn!("{} is not held against the part: {e}", copy.name);
                unchecked.push(copy.name.clone());
            }
        }
    }
    (out, unchecked)
}

/// A spot on a flat or round face of a copy, and the way out of the metal there.
struct CopyFace {
    index: usize,
    point: Vec3,
    n: Vec3,
    surface: FaceSurface,
}

/// Each flat or round face of a body, with a spot on it.
fn spots(b: &ModelBody) -> Vec<(usize, Vec3, FaceSurface)> {
    solidcraft_doc::naming::face_spots(b)
        .into_iter()
        .enumerate()
        .filter_map(|(i, spot)| spot.and_then(|spot| Some((i, spot.point, spot.surface?))))
        .filter(|(_, _, f)| matches!(f, FaceSurface::Plane { .. } | FaceSurface::Cylinder { .. }))
        .collect()
}

/// The spots to look at on the copy's flat and round faces: one of its own each, and the part's
/// spots that lie straight over it. Read in one kernel session: a session costs several times
/// what a question in it does.
fn round_and_flat(part: &ModelBody, copy: &ModelBody) -> Result<Vec<CopyFace>> {
    let (own, theirs) = (spots(copy), spots(part));
    Ok(probe(&copy.body, "casting faces", |k| {
        let mut out = Vec::new();
        let mut read = |index: usize, point: Vec3, surface: FaceSurface| {
            let n = Vec3::from(k.outward_normal(index, point.into())?).normalized()?;
            Some(CopyFace { index, point, n, surface })
        };
        for (i, p, f) in &own {
            out.extend(read(*i, *p, *f));
        }
        for (_, p, over) in &theirs {
            let there: Vec<(usize, Vec3, FaceSurface)> = own.iter().filter_map(|(i, _, f)| Some((*i, under(f, over, *p)?, *f))).collect();
            let away = |q: Vec3| (q - *p).length();
            // The part's face is still on the copy.
            if there.iter().any(|(i, q, f)| away(*q) <= NO_MOVE && read(*i, *q, *f).is_some()) {
                continue;
            }
            out.extend(there.into_iter().filter(|(_, q, _)| away(*q) > SHORT).filter_map(|(i, q, f)| read(i, q, f)));
        }
        out
    })?)
}

/// The point of the copy's surface `own` straight under `p`, a point of the part's surface
/// `theirs`, when the two run side by side.
fn under(own: &FaceSurface, theirs: &FaceSurface, p: Vec3) -> Option<Vec3> {
    match (own, theirs) {
        (FaceSurface::Plane { normal, point }, FaceSurface::Plane { normal: m, .. }) if along(normal.vec(), m.vec()) => {
            Some(p + normal.vec() * (*point - p).dot(normal.vec()))
        }
        (FaceSurface::Cylinder { origin, axis, radius }, FaceSurface::Cylinder { origin: o, axis: a, .. })
            if along(axis.vec(), a.vec()) && on_axis(*o, *origin, axis.vec()) =>
        {
            let d = p - *origin;
            let foot = *origin + axis.vec() * d.dot(axis.vec());
            Some(foot + (p - foot).normalized()? * *radius)
        }
        _ => None,
    }
}

/// One of the copy's faces with the part's faces that lie out past it, looking the same way: how
/// far out, and a round one's diameter. Nearest first.
struct Past<'a> {
    face: &'a CopyFace,
    theirs: Vec<(f64, Option<f64>)>,
}

/// The copy's faces that are not where the part has them, with the part's faces past each.
fn out_past<'a>(part: &ModelBody, faces: &'a [CopyFace]) -> Result<Vec<Past<'a>>> {
    let theirs: Vec<(usize, FaceSurface)> = (0..part.body.face_count()).filter_map(|i| face_surface(&part.body, i).map(|f| (i, f))).collect();
    Ok(probe(&part.body, "casting against the part", |k| {
        let mut out = Vec::new();
        for face in faces {
            let mut there: Vec<(usize, f64, Option<f64>)> = theirs.iter().filter_map(|(i, f)| past(face, f).map(|(by, d)| (*i, by, d))).collect();
            there.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut looks_the_same_way = |i: usize, by: f64| {
                let n = k.outward_normal(i, (face.point + face.n * by).into());
                n.and_then(|n| Vec3::from(n).normalized()).is_some_and(|n| n.dot(face.n) > 1.0 - SAME_SIZE)
            };
            if there.iter().any(|(i, by, _)| by.abs() <= NO_MOVE && looks_the_same_way(*i, *by)) {
                continue;
            }
            there.retain(|(i, by, _)| *by > SHORT && looks_the_same_way(*i, *by));
            if !there.is_empty() {
                out.push(Past { face, theirs: there.into_iter().map(|(_, by, d)| (by, d)).collect() });
            }
        }
        out
    })?)
}

/// How far out of the copy's `face` the part's surface `theirs` is, when it is the same kind of
/// surface the same way round, and a round one's diameter.
fn past(face: &CopyFace, theirs: &FaceSurface) -> Option<(f64, Option<f64>)> {
    match (&face.surface, theirs) {
        (FaceSurface::Plane { .. }, FaceSurface::Plane { normal, point }) if along(normal.vec(), face.n) => {
            Some(((*point - face.point).dot(face.n), None))
        }
        (FaceSurface::Cylinder { origin, axis, radius }, FaceSurface::Cylinder { origin: o, axis: a, radius: r })
            if along(a.vec(), axis.vec()) && on_axis(*o, *origin, axis.vec()) =>
        {
            Some((if faces_axis(face.n, face.point, *origin, axis.vec()) { radius - r } else { r - radius }, Some(2.0 * r)))
        }
        _ => None,
    }
}

/// The nearest of the part's faces past the copy's that has the part's metal in front of it and
/// none of the copy's.
fn short_face(part: &ModelBody, copy: &ModelBody, Past { face, theirs }: Past<'_>) -> Option<ShortFace> {
    let (by, diameter) = theirs.into_iter().find(|(by, _)| {
        let halfway = face.point + face.n * (by / 2.0);
        part.body.contains(halfway) && !copy.body.contains(halfway) && !part.body.contains(face.point + face.n * (by + SHORT / 2.0))
    })?;
    let n = face.n;
    let (kind, side) = match &face.surface {
        FaceSurface::Cylinder { origin, axis, .. } if faces_axis(n, face.point, *origin, axis.vec()) => ("hole", None),
        FaceSurface::Cylinder { .. } => ("boss", None),
        _ => ("flat", [(n.x, "X"), (n.y, "Y"), (n.z, "Z")].into_iter().find(|(c, _)| c.abs() > 1.0 - SAME_SIZE)),
    };
    let name = solidcraft_doc::naming::face_names(copy).get(face.index)?.clone();
    Some(ShortFace {
        face: format_geometry_ref(&copy.name, &name),
        kind: kind.to_string(),
        side: side.map(|(c, a)| format!("{}{a}", if c > 0.0 { "+" } else { "-" })),
        diameter,
        by,
    })
}

/// The changes made to `copies`, as the setup form lists them.
pub fn casting_changes(s: &Session, asked: &[String]) -> CastingChanges {
    let part: Vec<Option<String>> = asked.iter().map(|b| copied_from(s, b)).collect();
    let copies = !part.is_empty() && part.iter().all(Option::is_some);
    let mut found: Vec<(usize, CastingChange)> = Vec::new();
    for g in &s.doc.timeline_groups {
        // Only a folder made wholly of changes to the copies: one the user made round other work
        // is theirs.
        let kinds: Option<Vec<Vec<String>>> = g.features.iter().map(|id| s.doc.feature(*id).and_then(changed)).collect();
        let bodies: Vec<String> = kinds.unwrap_or_default().into_iter().flatten().collect();
        if !g.joints.is_empty() || bodies.is_empty() || !bodies.iter().all(|b| asked.contains(b)) {
            continue;
        }
        let at = s.doc.features.iter().position(|f| g.features.contains(&f.id)).unwrap_or(usize::MAX);
        let error = s.model.results.iter().filter(|f| g.features.contains(&f.id)).find_map(|f| f.error.clone());
        found.push((at, CastingChange { change: g.id, name: g.name.clone(), error }));
    }
    found.sort_by_key(|(at, _)| *at);
    CastingChanges {
        copies,
        part: part.into_iter().flatten().collect(),
        changes: found.into_iter().map(|(_, c)| c).collect(),
        short: Vec::new(),
        unchecked: Vec::new(),
    }
}

/// Whether every one of `bodies` is a copy of the part that is still the part: nothing changed the
/// copy, nor the part since it was copied. A stock like that leaves nothing to cut.
pub fn still_the_part(s: &Session, bodies: &[String]) -> bool {
    let parts: Vec<Option<String>> = bodies.iter().map(|b| copied_from(s, b)).collect();
    if parts.is_empty() || parts.iter().any(Option::is_none) {
        return false;
    }
    let built = s.body_features();
    let at = |id: &u64| s.doc.features.iter().position(|f| f.id == *id);
    bodies.iter().zip(parts.iter().flatten()).all(|(copy, part)| match (built.get(copy).map(Vec::as_slice), built.get(part)) {
        (Some([made]), Some(part)) => part.iter().all(|f| at(f) < at(made)),
        _ => false,
    })
}

/// The changes that no longer work in the stock of `setup`, or of the earlier setups its stock
/// comes from: `(setup name, change name)`, earliest setup last.
pub(crate) fn broken_changes(s: &Session, setup: &Setup) -> Vec<(String, String)> {
    let mfg = &s.doc.manufacture;
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut now = Some(setup);
    while let Some(setup) = now.filter(|x| !seen.contains(&x.id.as_str())) {
        seen.push(&setup.id);
        now = match &setup.stock {
            Stock::FromSetup { setup: earlier, .. } => mfg.setup(earlier),
            Stock::Body { body, also } => {
                let bodies: Vec<String> = std::iter::once(body).chain(also).cloned().collect();
                let broken = casting_changes(s, &bodies).changes.into_iter().filter(|c| c.error.is_some());
                out.extend(broken.map(|c| (setup.name.clone(), c.name)));
                None
            }
            _ => None,
        };
    }
    out
}

fn undo_change(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.stock.undo_change";
    let r: UndoChangeParams = crate::schema::read(CMD, p)?;
    if r.changes.is_empty() {
        return Err(bad(CMD, "pick a change to take back"));
    }
    let mut scratch = workbench(s, None, CMD)?;
    let done = scratch.execute("timeline.delete", &json!({"groups": r.changes}))?;
    let broken: Vec<u64> =
        done.get("failing").and_then(Value::as_array).into_iter().flatten().filter_map(|f| f.get("feature").and_then(Value::as_u64)).collect();
    let mut failing: Vec<String> = Vec::new();
    for id in broken {
        let folder = scratch.doc.timeline_groups.iter().find(|g| g.features.contains(&id)).map(|g| g.name.clone());
        let name = folder.or_else(|| scratch.doc.feature(id).map(|f| f.name.clone()));
        failing.extend(name.filter(|n| !failing.contains(n)));
    }
    accept(s, scratch)?;
    reply(CMD, UndoneChanges { removed: r.changes, failing })
}

#[cfg(test)]
#[path = "manufacture_casting_tests.rs"]
mod tests;
