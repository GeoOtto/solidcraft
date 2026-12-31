//! `print.measure_faces`: the size of a callout taken off the faces a person picks, for one the
//! match didn't find or found on the wrong thing. Two faces give the distance between them (a hole
//! or other round face counts from its centre line), one round face its diameter or radius, one
//! chamfer its leg. It is checked against the print's limits and stands on the row like a matched
//! size, so accepting it makes the same dimension (George, 2026-12-24: "What do I point to on a
//! distance measurement when it's a measurement between two faces?").

use serde_json::{Value, json};
use solidcraft_cam_sheet::features::{Feature, FeatureKind, PrintUnits};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintFace, PrintRow, PrintSize};
use solidcraft_kernel::api::record::Vec3;
use solidcraft_kernel::{FaceSurface, affine};

use super::CommandSpec;
use super::print_accept::{limits_hold, makes_dimension, only_a_note, standing};
use super::print_match::{MM_PER_INCH, as_written, chamfer_of, said_scale};
use super::print_outline::{self, OUTLINE, Pick};
use super::print_to_model::{NOT_FOUND_WORDS, NOT_OKD, face_point, tolerance_from};
use crate::params::bad;
use crate::schema::print_features::{PrintAlsoFits, PrintMeasureFacesParams, PrintMeasuredFaces};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.measure_faces";
const CONTRACT: TypedContract<PrintMeasureFacesParams> = TypedContract::new();
/// Two directions are one when their cosine is this close to one either way.
const PARALLEL: f64 = 1.0 - 1e-9;
/// A direction is across another when their cosine is below this.
const ACROSS: f64 = 1e-6;
/// A size smaller than this is none, model mm.
const LEAST_MM: f64 = 1e-6;
/// Two sizes this close are one, model mm.
const SAME_MM: f64 = 1e-3;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Measure Print Callout", crate::checked!("print.measure_faces", measure_faces))
    .begins_edit()
    .icon("measure")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintMeasuredFaces>)
    .params(
        "plane (the print's), row (balloon number), faces: [{body, index}], edges?: [{body, index}] (two, faces or edges, for a distance or an angle; one round face for a \
         diameter or radius; one chamfer face) → number, what, model_mm (degrees for an angle), print_mm, status (matched: inside the \
         print's limits, or outside), makes_dimension. The size measured between the faces, on the exact model, stands on the row as a \
         matched one does and print.accept takes it. One undo step.",
    )];

fn measure_faces(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintMeasureFacesParams = crate::schema::read(CMD, p)?;
    let index = s
        .doc
        .manufacture
        .prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(CMD, format!("no print on annotation plane {}", request.plane)))?;
    let mut record = s.doc.manufacture.prints[index].clone();
    let units = record.units.unwrap_or(PrintUnits::Inches);
    let row = record.rows.iter_mut().find(|r| r.number == request.row).ok_or_else(|| bad(CMD, "not a row of this print"))?;
    if row.accepted && standing(s, row) {
        return Err(bad(CMD, "that row is already accepted: undo, or delete it from the model first"));
    }
    if row.never_looked_for() {
        return Err(bad(CMD, "that row is a note, not a size"));
    }
    if row.size.as_ref().is_some_and(|z| z.kind == "thread") || row.listed.as_ref().is_some_and(|f| f.kind == FeatureKind::Thread) {
        return Err(bad(CMD, "a thread is checked with a gauge, not measured: keep it as its note"));
    }
    let listed = row.listed.as_deref().ok_or_else(|| bad(CMD, "that row was put on by an older version: read the print again first"))?;
    let scale = if row.listed_units.unwrap_or(units) == PrintUnits::Inches { MM_PER_INCH } else { 1.0 };
    // The value and limits the match worked with, where the row kept them.
    let kept = row.size.as_ref().filter(|z| z.nominal.is_some());
    let mut size = asked_for(listed, scale);
    if let Some(z) = kept {
        size.nominal = z.nominal;
        // A row saved with a value and no limits keeps the ones just worked out: with none, any two
        // faces would match.
        if z.upper.is_some() || z.lower.is_some() {
            (size.upper, size.lower) = (z.upper, z.lower);
        }
    }
    (size.count, size.by_hand) = (row.count_said.unwrap_or(listed.count).max(1), true);

    let faces: Vec<PrintFace> = {
        let st = s.world_state()?;
        let mut faces: Vec<PrintFace> = Vec::new();
        for f in &request.faces {
            let body = st.body(&f.body).ok_or_else(|| bad(CMD, format!("no body {}", f.body)))?;
            if f.index >= body.body.face_count() {
                return Err(bad(CMD, format!("{} has no face {}", f.body, f.index)));
            }
            let name = solidcraft_doc::naming::face_names(body).get(f.index).cloned();
            faces.push(PrintFace { body: f.body.clone(), index: f.index, name });
        }
        faces
    };
    let measured = {
        let st = s.world_state()?;
        let mut edges = Vec::new();
        for e in &request.edges {
            let body = st.body(&e.body).ok_or_else(|| bad(CMD, format!("no body {}", e.body)))?;
            if e.index >= body.body.edge_count() {
                return Err(bad(CMD, format!("{} has no edge {}", e.body, e.index)));
            }
            edges.push(Pick::Edge(&body.body, e.index));
        }
        measure(&st, &size, &faces, &edges).map_err(|why| bad(CMD, why))?
    };
    // One round face on a plain length is a diameter whose sign the print drew as lines.
    if size.kind == "linear" && measured.what == "diameter" {
        size.kind = "diameter".into();
    } else if size.kind == "diameter" && row.diameter_sign == Some(false) && measured.what != "diameter" {
        // Taken for a diameter with no sign on the print: two faces say it is a distance.
        size.kind = "linear".into();
    }
    let candidate = PrintCandidate { note_only: makes_dimension(&size.kind, &measured.what) && only_a_note(s, &size.kind, &measured), ..measured };
    size.status = if limits_hold(&candidate, &size) == Some(false) { "outside" } else { "matched" }.into();
    size.candidates = vec![candidate.clone()];
    let (how, also) = {
        let st = s.world_state()?;
        let (how, also) = ways(&st, &candidate, &size);
        (how.map(str::to_owned), also)
    };
    let reply = PrintMeasuredFaces {
        number: row.number,
        what: candidate.what.clone(),
        model_mm: candidate.size,
        print_mm: size.nominal,
        status: size.status.clone(),
        makes_dimension: !candidate.note_only && makes_dimension(&size.kind, &candidate.what),
        how,
        also,
    };
    row.tolerance_from = tolerance_from(listed);
    row.size = Some(size);
    row.one_of = None;
    row.why = None;
    row.left_off = false;
    super::print_places::settle(row, &[]);
    // Its note goes to the first face, and no longer says it wasn't found.
    let at = match faces.first() {
        Some(f) => face_point(s, &f.body, f.index)?,
        None => None,
    };
    if let Some(note) = row.note.and_then(|id| s.doc_mut().notes.iter_mut().find(|n| n.id == id)) {
        note.text = note.text.replace(&format!("{NOT_FOUND_WORDS}  {NOT_OKD}"), &format!("  {NOT_OKD}"));
        if let Some(at) = at {
            note.anchor = at;
        }
    }
    super::manufacture::manufacture(s).prints[index] = record;
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// What the print asks of a row's size, in model mm (degrees for an angle): its kind, value and
/// limits, the print's own, the title block's, or with neither the places the number is written
/// to (as the match reads it), so two wrong faces never read as inside.
fn asked_for(f: &Feature, scale: f64) -> PrintSize {
    let per = if f.kind == FeatureKind::Angle { 1.0 } else { scale };
    let kind = serde_json::to_value(f.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let own = f.upper.is_some() || f.lower.is_some();
    let (upper, lower) = if own { (f.upper, f.lower) } else { (f.default_upper, f.default_lower) };
    let mm = |v: Option<f64>| v.map(|v| v * per);
    let (mut upper, mut lower) = (mm(upper), mm(lower));
    if upper.is_none() && lower.is_none() {
        let angle = f.kind == FeatureKind::Angle;
        // A callout in the other unit has its places in that unit ("6.0 MM" on an inch print).
        let unit = if angle { 1.0 } else { said_scale(std::slice::from_ref(&f.nominal_text), f.nominal_text.contains('['), scale) };
        let half = as_written(f.places.and_then(|p| i32::try_from(p).ok()), angle) * unit;
        (upper, lower) = (Some(half), Some(-half));
    }
    PrintSize { kind, nominal: mm(f.nominal), upper, lower, ..PrintSize::default() }
}

/// Measures a row read again on the faces a person picked for it before, against its new limits.
/// Why not, when it can't: the callout is another one now, or a face is gone.
pub(super) fn again(s: &mut Session, print: usize, old: &PrintRow) -> std::result::Result<(), String> {
    let record = s.doc.manufacture.prints.get(print).ok_or("the print is gone")?;
    let plane = record.plane;
    if !record.rows.iter().any(|r| r.number == old.number && r.text == old.text && !r.accepted && !r.left_off) {
        return Err("the print says something else there now".into());
    }
    let faces = old.size.as_ref().and_then(|z| z.candidates.first()).map(|c| c.faces.clone()).unwrap_or_default();
    let mut picked = Vec::new();
    {
        let st = s.world_state().map_err(|e| e.to_string())?;
        for f in &faces {
            let body = st.body(&f.body).ok_or_else(|| format!("{} is gone", f.body))?;
            let index = match &f.name {
                Some(name) => solidcraft_doc::naming::face_names(body).iter().position(|n| n == name),
                None => (f.index < body.body.face_count()).then_some(f.index),
            };
            picked.push(json!({"body": f.body, "index": index.ok_or("a face it was measured on is gone")?}));
        }
    }
    measure_faces(s, &json!({"plane": plane, "row": old.number, "faces": picked})).map(|_| ()).map_err(|e| e.to_string())
}

/// The distances between two round faces that run the same way, with which each is: straight
/// between their centres, or along a model axis across them.
fn round_readings(axis: [f64; 3], c: [f64; 3], d: [f64; 3]) -> Vec<(&'static str, f64)> {
    let v = [d[0] - c[0], d[1] - c[1], d[2] - c[2]];
    let run = dot(axis, v);
    let flat = [v[0] - axis[0] * run, v[1] - axis[1] * run, v[2] - axis[2] * run];
    let straight = affine::unit_axis_direction(flat, 0.0).map_or(0.0, |u| dot(u, flat).abs());
    let along = ["x", "y", "z"].into_iter().zip(flat.map(f64::abs));
    std::iter::once(("straight", straight)).chain(along).filter(|(_, v)| *v > LEAST_MM).collect()
}

/// Every way a size's faces can be read, where there is more than one: two round faces', or a
/// chamfer's two legs.
fn readings(st: &ModelState, c: &PrintCandidate) -> Vec<(&'static str, f64)> {
    match (c.what.as_str(), &c.faces[..]) {
        ("hole_spacing", [a, b]) => match (picked(st, a), picked(st, b)) {
            (Some(Picked::Round(axis, p, _)), Some(Picked::Round(_, q, _))) => round_readings(axis, p, q),
            _ => Vec::new(),
        },
        ("chamfer", [f, ..]) => {
            let legs = st.body(&f.body).and_then(|b| chamfer_of(&b.body, f.index)).map(|c| c.legs);
            legs.into_iter().flatten().map(|(leg, _)| ("leg", leg)).collect()
        }
        _ => Vec::new(),
    }
}

/// Which way a distance between two round faces was measured (none where they all give one size),
/// and another way to read the same faces whose size is inside the row's limits too, nearest first.
pub(super) fn ways(st: &ModelState, c: &PrintCandidate, size: &PrintSize) -> (Option<&'static str>, Option<PrintAlsoFits>) {
    let all = readings(st, c);
    let same = |v: f64| (v - c.size).abs() <= SAME_MM;
    if all.iter().all(|(_, v)| same(*v)) {
        return (None, None);
    }
    let how = all.iter().find(|(how, v)| *how != "leg" && same(*v)).map(|(how, _)| *how);
    let inside = |v: f64| limits_hold(&PrintCandidate { size: v, ..PrintCandidate::default() }, size) == Some(true);
    if !inside(c.size) {
        return (how, None);
    }
    let off = |v: f64| size.nominal.map_or(0.0, |n| (v - n).abs());
    let others = all.iter().filter(|(_, v)| !same(*v) && inside(*v));
    let also = others.min_by(|(_, a), (_, b)| off(*a).total_cmp(&off(*b)));
    (how, also.map(|(how, v)| PrintAlsoFits { how: (*how).into(), model_mm: *v }))
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    affine::distance_along([0.0; 3], a, b)
}

/// A picked face: a flat (its normal and a point) or a round one (its axis, a point on it, and its
/// radius).
enum Picked {
    Flat([f64; 3], [f64; 3]),
    Round([f64; 3], [f64; 3], f64),
    Cone(f64),
}

fn picked(st: &ModelState, f: &PrintFace) -> Option<Picked> {
    Some(match solidcraft_kernel::face_surface(&st.body(&f.body)?.body, f.index)? {
        FaceSurface::Plane { normal, point } => Picked::Flat(arr(normal.into()), arr(point)),
        FaceSurface::Cylinder { origin, axis, radius } => Picked::Round(arr(axis.into()), arr(origin), radius),
        FaceSurface::Torus { center, axis, minor, .. } => Picked::Round(arr(axis.into()), arr(center), minor),
        FaceSurface::Cone { half_angle, .. } => Picked::Cone(2.0 * half_angle.to_degrees()),
        _ => return None,
    })
}

/// The size between what was picked, of the kind the row asks for; else why not, in shop words.
fn measure(st: &ModelState, asked: &PrintSize, faces: &[PrintFace], edges: &[Pick]) -> std::result::Result<PrintCandidate, String> {
    if faces.len() + edges.len() == 2 && asked.kind == "linear" {
        let own: Vec<Pick> = faces.iter().filter_map(|f| Some(Pick::Face(&st.body(&f.body)?.body, f.index))).chain(edges.iter().copied()).collect();
        let off = |size: f64| asked.nominal.map_or(0.0, |n| (size - n).abs());
        let found = match own[..] {
            [a, b] => print_outline::between(a, b).into_iter().min_by(|(a, _), (b, _)| off(*a).total_cmp(&off(*b))),
            _ => None,
        };
        // Between two faces as a face or a hole's center gives it where that is inside the print's
        // limits, else a round one's outermost point if it is nearer what the print says.
        let faced = if edges.is_empty() { Some(measure_faced(st, asked, faces)) } else { None };
        return match (faced, found) {
            (Some(Ok(c)), Some((size, _))) if limits_hold(&c, asked) == Some(true) || off(c.size) <= off(size) + SAME_MM => Ok(c),
            (Some(Ok(c)), None) => Ok(c),
            (_, Some((size, at))) => {
                Ok(PrintCandidate { what: OUTLINE.into(), size, faces: faces.to_vec(), at: at.to_vec(), ..PrintCandidate::default() })
            }
            (Some(Err(why)), None) => Err(why),
            (None, None) => Err("those two don't run the same way, so there is no one distance between them".into()),
        };
    }
    if !edges.is_empty() {
        return Err(match asked.kind.as_str() {
            "angle" => "an angle is measured between two faces, not at an edge",
            _ => "pick the faces it is measured on: an edge is only for a distance",
        }
        .into());
    }
    measure_faced(st, asked, faces)
}

fn measure_faced(st: &ModelState, asked: &PrintSize, faces: &[PrintFace]) -> std::result::Result<PrintCandidate, String> {
    let made = |what: &str, size: f64, at: Vec<[f64; 3]>| {
        if size.is_finite() && size > LEAST_MM {
            Ok(PrintCandidate { what: what.into(), size, faces: faces.to_vec(), at, ..PrintCandidate::default() })
        } else {
            Err("those two faces are level with each other, so there is no distance between them".into())
        }
    };
    // Of several ways to read the faces, the one nearest the print's value.
    let nearest = |sizes: &[f64]| {
        let off = |v: &f64| asked.nominal.map_or(0.0, |n| (v - n).abs());
        sizes.iter().copied().min_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or(0.0)
    };
    const NOT_READ: &str = "that face is not flat or round, so it can't be measured";
    match faces {
        [f] => match picked(st, f).ok_or(NOT_READ)? {
            Picked::Round(_, _, r) if asked.kind == "radius" => made("radius", r, Vec::new()),
            Picked::Round(_, _, r) if asked.kind != "angle" && asked.kind != "chamfer" => made("diameter", 2.0 * r, Vec::new()),
            Picked::Cone(degrees) if asked.kind == "angle" => made("angle", degrees, Vec::new()),
            _ if asked.kind == "chamfer" => {
                let body = &st.body(&f.body).ok_or("that body is gone")?.body;
                let found = chamfer_of(body, f.index).ok_or("that face is not a chamfer between two flat or round faces")?;
                made("chamfer", nearest(&found.legs.map(|(leg, _)| leg)), vec![found.at])
            }
            _ => Err("one flat face has no size: pick the two faces it is measured between".into()),
        },
        [a, b] => match (picked(st, a).ok_or(NOT_READ)?, picked(st, b).ok_or(NOT_READ)?) {
            (Picked::Flat(n, _), Picked::Flat(m, _)) if asked.kind == "angle" => {
                let between = solidcraft_kernel::angle_between_deg(n, m);
                made("angle", nearest(&[between, 180.0 - between]), Vec::new())
            }
            // An angle, a radius or a chamfer is never a distance.
            _ if asked.kind == "angle" => Err("an angle is measured between two flat faces, or on one tapered one".into()),
            _ if matches!(asked.kind.as_str(), "radius" | "chamfer") => Err("pick the one face it is the size of".into()),
            (Picked::Flat(n, p), Picked::Flat(m, q)) => {
                if dot(n, m).abs() < PARALLEL {
                    return Err("those two faces are not parallel, so there is no one distance between them".into());
                }
                made("distance", affine::distance_along(p, n, q).abs(), Vec::new())
            }
            (Picked::Flat(n, p), Picked::Round(axis, c, _)) | (Picked::Round(axis, c, _), Picked::Flat(n, p)) => {
                if dot(n, axis).abs() > ACROSS {
                    return Err("that round face doesn't run along the flat one, so there is no one distance between them".into());
                }
                made("hole_to_face", affine::distance_along(p, n, c).abs(), vec![c])
            }
            (Picked::Round(axis, c, _), Picked::Round(other, d, _)) => {
                if dot(axis, other).abs() < PARALLEL {
                    return Err("those two round faces don't run the same way, so there is no one distance between them".into());
                }
                let sizes: Vec<f64> = round_readings(axis, c, d).into_iter().map(|(_, v)| v).collect();
                made("hole_spacing", nearest(&sizes), vec![c, d])
            }
            _ => Err("a tapered face has no one distance to another: pick flat or round faces".into()),
        },
        _ => Err("pick one round face, or the two faces it is measured between".into()),
    }
}
