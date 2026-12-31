//! `print.match`: callouts read from a customer's print matched to the model's exact sizes
//! (cam-plan "Plan - Imported curves, scribing, PMI and found threads", piece E3).
//!
//! - **Sizes of the model, all exact:** the holes as `inspect.holes` reads them (diameter, count
//!   of like holes, depth, THRU, counterbore and countersink); the distances between parallel flat
//!   faces, from each plane's own normal and point as the kernel holds it; from a round edge
//!   along such a direction where no flat face is (a taper's start on a pin) to the flat faces
//!   and the other such edges (`edge_distance`); the radius and
//!   diameter of every round face (cylinder, a round's tube); the included angle of every cone
//!   and the angles between flat faces; where the holes are (each centre from every flat level
//!   across its axis, centre to centre, and bolt circles round a round face's axis). Nothing is
//!   measured on a mesh.
//! - **Limits:** the callout's own deviations; else the title block's default for the number of
//!   decimal places it was written with; else half its last written place either way. A
//!   fraction takes the title block's fractional default.
//! - **Which sizes a callout is compared with:** by its kind. A hole note or a value with a
//!   diameter sign looks at holes and round faces; a plain value at distances first, then
//!   diameters (a print may draw its diameter sign as lines, so a missing sign never rules out a
//!   diameter), then hole positions (ordinates, locations, spacings, bolt circles); a radius at
//!   round faces; an angle at cones and between faces; a chamfer at chamfer faces by its leg,
//!   whose angle must agree ("C" alone is 45°); a thread at holes
//!   near its major diameter, loosely, since customers model tapped holes at any size.
//! - **What a row says:** `matched` when exactly one kind of size is within the limits, `several`
//!   when more are (a person picks), `outside` with the nearest sizes when none is, and never a
//!   silent pick. The model is never changed to agree with the print.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use solidcraft_kernel::{FaceSurface, affine};

use super::CommandSpec;
use super::print_outline::{self, Outline};
use super::print_progress::{self, PRINT_STOPPED, PrintStep};
use crate::params::bad;
use crate::schema::print_match::{Candidate, FaceRef, MAX_CANDIDATES, MatchRow, MeasuredCounts, PrintMatch, PrintMatchParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CONTRACT: TypedContract<PrintMatchParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("print.match", "Match Print Callouts", crate::checked!("print.match", print_match))
    .icon("measure")
    .noundo()
    .read_only()
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintMatch>)
    .params(
        "callouts: [callout as `solidcraft-cli print-callouts` reads it], bodies?: [body names] (default every solid body), units?: in|mm (default: read \
         from the print, else mm when the model's sizes fit only so, else in) → units, units_from, rows: per callout {number, kind, status (matched|several|outside|unmatched|not_a_size|\
         not_matched_yet), value_mm?, limits_mm?, limits_from?, candidates: [{what (hole|counterbore|countersink|distance|edge_distance|diameter|radius|angle|chamfer|hole_to_face|hole_spacing|hole_from_axis|bolt_circle), degrees? (a chamfer's angle), \
         size (mm, degrees for an angle), off, within, count?, faces: [{body, index, name?}], at?}], notes?}, measured: {holes, distances, rounds, \
         angles, positions, chamfers}, left_out",
    )];

/// How a matched size's note starts when a hole position fits too (print.features keys on it).
pub(crate) const ALSO_POSITION: &str = "also a hole position";
/// How a matched hole position's note starts when a round size fits too (print.features keys on it).
pub(crate) const ALSO_ROUND: &str = "also a round size";

/// How the note about a printed tolerance that is not in the row's limits starts (print.features
/// keys on it): the limits may be the title block's where the print gives its own.
pub(crate) const TOLERANCE_LEFT: &str = "the print also gives";

/// A size this close outside a limit is on it: a model drawn to the limit (2.000 for 2.000 +.001/-.000)
/// reads a few millionths of a millimetre either side once converted.
pub(super) const LIMIT_SLACK_MM: f64 = 1e-5;
/// The most callouts one call matches.
const MAX_CALLOUTS: usize = 5_000;
/// The most faces of one body read.
pub(super) const MAX_FACES: usize = 100_000;
/// The most faces a size that may be on several places names: one more says the list was cut, so
/// its places can't be told.
pub(super) const MAX_NAMED_FACES: usize = 64;
/// The most flat levels kept along one direction.
const MAX_LEVELS: usize = 400;
/// Two directions are one when their cosine is this close to one either way.
const PARALLEL: f64 = 1.0 - 1e-9;
/// A candidate this share of the limits' width nearer than the next is the match.
const CLEAR_SHARE: f64 = 0.25;
/// The kinds of size that say where a hole is.
const POSITIONS: [&str; 4] = ["hole_to_face", "hole_spacing", "bolt_circle", "hole_from_axis"];
/// A hole runs along a round face's axis when their cosine is this close to one either way (a
/// read model's hole axes carry the file's own rounding).
const HOLE_PARALLEL: f64 = 1.0 - 1e-6;
/// The most holes whose positions are measured.
const MAX_POSITION_HOLES: usize = 300;
/// The most hole position sizes kept.
const MAX_POSITION_SIZES: usize = 200_000;
/// Hole positions this close are one size, mm.
const POSITION_KEY_MM: f64 = 1e-4;
/// A direction is across a hole's axis when their cosine is below this.
const ACROSS: f64 = 1e-6;
/// Two sizes are one when this close, mm.
const SAME_MM: f64 = 1e-6;
/// Sizes within the limits this close are one size to the person checking (a 36.83 mm width
/// measured between two face pairs), mm: the first is used, not a pick between equals.
const SAME_SIZE_MM: f64 = 1e-4;
/// Says how many places on the model have the matched size.
pub(crate) const SAME_SIZE_PLACES: &str = "places on the model have this size";
/// The fewest callouts that must fit the model in mm before it says a print's unit: one or two
/// can fit by chance.
const FITS_TO_TELL: usize = 3;
/// A size this many limit-widths from the value is still listed as near.
const NEAR_WIDTHS: f64 = 10.0;
pub(crate) const MM_PER_INCH: f64 = 25.4;

/// A size of the model.
#[derive(Clone)]
struct Size {
    what: &'static str,
    size: f64,
    count: Option<usize>,
    faces: Vec<FaceRef>,
    at: Vec<[f64; 3]>,
    /// For a hole: depth (mm) and whether it runs through.
    depth: Option<f64>,
    through: Option<bool>,
    /// For a chamfer: its angle to the face its leg is measured along, degrees.
    degrees: Option<f64>,
}

fn arr(v: solidcraft_kernel::api::record::Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// The cosine of the angle between unit directions, from the kernel.
fn cosine(a: [f64; 3], b: [f64; 3]) -> f64 {
    affine::distance_along([0.0; 3], b, a)
}

pub(crate) fn print_match(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "print.match";
    let params: PrintMatchParams = serde_json::from_value(p.clone()).map_err(|e| bad(cmd, e.to_string()))?;
    if params.callouts.len() > MAX_CALLOUTS {
        return Err(bad(cmd, format!("at most {MAX_CALLOUTS} callouts")));
    }
    let (units, units_from) = match params.units.as_deref() {
        Some("in") => ("in", "given"),
        Some("mm") => ("mm", "given"),
        Some(other) => return Err(bad(cmd, format!("`units` is in or mm, not `{other}`"))),
        None => units_of(&params),
    };

    // The holes, as inspect.holes reads them.
    let mut sizes: Vec<Size> = Vec::new();
    let mut left_out = Vec::new();
    print_progress::step(PrintStep::Measuring { done: 0, total: 0 });
    let st = s.world_state()?;
    let fixtures = super::manufacture_fixture_left_out::not_the_part(s);
    let wanted = |name: &str| params.bodies.as_ref().map_or_else(|| !fixtures.contains(name), |b| b.iter().any(|n| n == name));
    if let Some(names) = &params.bodies {
        for n in names {
            if st.body(n).is_none() {
                return Err(bad(cmd, format!("no body `{n}`")));
            }
        }
    }
    let body_names: Vec<String> = st.bodies.iter().filter(|b| wanted(&b.name) && !b.body.is_mesh()).map(|b| b.name.clone()).collect();
    for b in st.bodies.iter().filter(|b| wanted(&b.name) && b.body.is_mesh()) {
        left_out.push(format!("{}: a mesh body has no exact sizes", b.name));
    }
    let faces_total: usize = st.bodies.iter().filter(|b| body_names.contains(&b.name)).map(|b| b.body.face_count()).filter(|n| *n <= MAX_FACES).sum();
    drop(st);
    let mut hole_count = 0;
    let mut hole_points: Vec<HolePoint> = Vec::new();
    for name in &body_names {
        go_on()?;
        let found = super::holes::holes(s, &json!({"body": name}))?;
        let holes = found["holes"].as_array().cloned().unwrap_or_default();
        for h in &holes {
            if let (Ok(at), Ok(axis)) =
                (serde_json::from_value::<[f64; 3]>(h["center"].clone()), serde_json::from_value::<[f64; 3]>(h["axis"].clone()))
                && hole_points.len() < MAX_POSITION_HOLES
            {
                hole_points.push(HolePoint { at, axis });
            }
        }
        if holes.len() > MAX_POSITION_HOLES {
            left_out.push(format!("{name}: hole positions past the first {MAX_POSITION_HOLES} holes"));
        }
        for g in found["groups"].as_array().into_iter().flatten() {
            let quantity = g["quantity"].as_u64().unwrap_or(1) as usize;
            hole_count += quantity;
            let at: Vec<[f64; 3]> = g["holes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| holes.get(i.as_u64()? as usize))
                .filter_map(|h| serde_json::from_value::<[f64; 3]>(h["center"].clone()).ok())
                .collect();
            let base = Size {
                what: "hole",
                size: 0.0,
                count: Some(quantity),
                faces: Vec::new(),
                at,
                depth: g["depth"].as_f64(),
                through: g["through"].as_bool(),
                degrees: None,
            };
            if let Some(d) = g["diameter"].as_f64() {
                sizes.push(Size { size: d, ..base.clone() });
            }
            if let Some(d) = g["counterbore"]["diameter"].as_f64() {
                sizes.push(Size { what: "counterbore", size: d, depth: g["counterbore"]["depth"].as_f64(), ..base.clone() });
            }
            if let Some(d) = g["countersink"]["diameter"].as_f64() {
                sizes.push(Size { what: "countersink", size: d, ..base.clone() });
            }
        }
    }

    // Flat levels, round faces and cones, from the kernel's exact surfaces.
    let st = s.world_state()?;
    let mut planes: Vec<([f64; 3], f64, FaceRef)> = Vec::new();
    let mut axes: Vec<([f64; 3], [f64; 3], FaceRef)> = Vec::new();
    let mut rims: Vec<([f64; 3], [f64; 3])> = Vec::new();
    let mut chamfers = 0;
    let mut rims_full = false;
    let mut rounds = 0;
    let mut angles = 0;
    let mut faces_done = 0;
    for b in st.bodies.iter().filter(|b| body_names.contains(&b.name)) {
        // Round edges: their centre and axis, for lengths to where no flat face is.
        let edges = b.body.edge_count();
        if edges > MAX_FACES {
            left_out.push(format!("{}: round edges past {MAX_FACES} edges", b.name));
        }
        for e in 0..edges.min(MAX_FACES) {
            if let Some(solidcraft_kernel::EdgeCurveKind::Circle { center, axis, .. }) = b.body.edge_curve(e).map(|c| c.kind()) {
                if rims.len() < MAX_RIMS {
                    rims.push((arr(center), arr(axis.into())));
                } else if !rims_full {
                    rims_full = true;
                    left_out.push(format!("{}: round edges past the first {MAX_RIMS}, for lengths to where no flat face is", b.name));
                }
            }
        }
        let names = solidcraft_doc::naming::face_names(b);
        let count = b.body.face_count();
        if count > MAX_FACES {
            left_out.push(format!("{}: more than {MAX_FACES} faces", b.name));
            continue;
        }
        for index in 0..count {
            go_on()?;
            faces_done += 1;
            print_progress::step(PrintStep::Measuring { done: faces_done, total: faces_total });
            let face = FaceRef { body: b.name.clone(), index, name: names.get(index).cloned() };
            match solidcraft_kernel::face_surface(&b.body, index) {
                Some(FaceSurface::Plane { normal, point }) => {
                    let n = arr(normal.into());
                    planes.push((n, affine::distance_along([0.0; 3], n, arr(point)), face));
                }
                Some(FaceSurface::Cylinder { origin, axis, radius }) => {
                    rounds += 1;
                    if axes.len() < MAX_POSITION_HOLES {
                        axes.push((arr(origin), arr(axis.into()), face.clone()));
                    }
                    push_round(&mut sizes, "radius", radius, face.clone());
                    push_round(&mut sizes, "diameter", 2.0 * radius, face);
                }
                Some(FaceSurface::Torus { minor, .. }) => {
                    rounds += 1;
                    push_round(&mut sizes, "radius", minor, face);
                }
                Some(FaceSurface::Cone { half_angle, .. }) => {
                    angles += 1;
                    push_round(&mut sizes, "angle", 2.0 * half_angle.to_degrees(), face);
                }
                _ => {}
            }
        }
        let mut rings: Vec<Ring> = Vec::new();
        for index in 0..count {
            go_on()?;
            let Some(found) = chamfer_of(&b.body, index) else { continue };
            // The other half of a round chamfer already seen is the same place, not one more.
            let again = found.ring.as_ref().is_some_and(|r| rings.iter().any(|o| same_ring(o, r)));
            let face = FaceRef { body: b.name.clone(), index, name: names.get(index).cloned() };
            chamfers += push_chamfer(&mut sizes, &found, again, &face);
            rings.extend(found.ring.filter(|_| !again));
        }
    }
    drop(st);
    go_on()?;
    print_progress::step(PrintStep::Matching { done: 0, total: params.callouts.len() });
    let (distances, directions) = plane_sizes(&planes, &mut sizes);
    let distances = distances + rim_sizes(&directions, &rims, &mut sizes);
    angles += plane_angles(&planes, &mut sizes);
    let positions = position_sizes(&directions, &hole_points, &axes, &mut sizes);

    let defaults: Vec<&crate::schema::print_match::DefaultIn> = params.callouts.iter().flat_map(|c| &c.defaults).collect();
    let design_units = s.doc.units.clone();
    let read_in = |units: &str| -> Result<Vec<MatchRow>> {
        let scale = if units == "in" { MM_PER_INCH } else { 1.0 };
        let mut rows = Vec::with_capacity(params.callouts.len());
        for (n, c) in params.callouts.iter().enumerate() {
            go_on()?;
            print_progress::step(PrintStep::Matching { done: n + 1, total: params.callouts.len() });
            rows.push(match_one(c, &sizes, scale, units, &defaults, &design_units));
        }
        Ok(rows)
    };
    let mut rows = read_in(units)?;
    let (mut units, mut units_from) = (units, units_from);
    // A print that doesn't say its unit: the model says it, when its sizes fit in mm and not in
    // inches (a metric finger whose every callout was "not found", George, 2026-12-23).
    if units_from == "default" {
        let metric = read_in("mm")?;
        let (inch_fits, metric_fits) = (fitting(&rows), fitting(&metric));
        if metric_fits >= FITS_TO_TELL && metric_fits > 2 * inch_fits {
            (rows, units, units_from) = (metric, "mm", "model");
        }
    }
    from_outline(s, &body_names, &params.callouts, &mut rows)?;
    let reply = PrintMatch {
        units: units.to_owned(),
        units_from: units_from.to_owned(),
        rows,
        measured: MeasuredCounts { holes: hole_count, distances, rounds, angles, positions, chamfers },
        left_out,
    };
    serde_json::to_value(reply).map_err(|e| crate::EngineError::Other(e.to_string()))
}

/// A plain length no face, round or hole of the part fits is looked for on its edges and round ends.
/// What fits there is for a person or the print's own lines to settle: edges are many, so two of
/// them may be the right distance apart by chance.
fn from_outline(s: &Session, bodies: &[String], callouts: &[crate::schema::print_match::CalloutIn], rows: &mut [MatchRow]) -> Result<()> {
    let mut outline: Option<Outline> = None;
    for (c, row) in callouts.iter().zip(rows) {
        let plain = c.kind == "dimension" && !c.diameter_sign && matches!(row.status.as_str(), "outside" | "unmatched");
        let (true, Some(value), Some(limits)) = (plain, row.value_mm, row.limits_mm) else { continue };
        go_on()?;
        let outline = match &mut outline {
            Some(read) => read,
            none => none.insert(Outline::of(&*s.world_state()?, bodies, go_on)?),
        };
        let [low, high] = [limits[0] - LIMIT_SLACK_MM, limits[1] + LIMIT_SLACK_MM];
        let near = outline.near(value, [low, high], super::print_features::MAX_KEPT_CANDIDATES, MAX_OUTLINE_PLACES);
        if near.is_empty() {
            continue;
        }
        row.status = "several".to_owned();
        row.notes.push(FROM_OUTLINE.to_owned());
        let sized = |(size, at): (f64, Vec<[f64; 3]>)| Candidate {
            what: print_outline::OUTLINE.to_owned(),
            size,
            off: size - value,
            within: true,
            count: None,
            faces: Vec::new(),
            at,
            degrees: None,
        };
        row.candidates.splice(0..0, near.into_iter().map(sized));
        row.candidates.truncate(MAX_CANDIDATES);
    }
    Ok(())
}

/// The most places of one length on the part's edges that are named, two points each.
const MAX_OUTLINE_PLACES: usize = 8;
/// Said of a length found only on the part's edges and round ends.
const FROM_OUTLINE: &str = "no face or hole is that far from another; an edge or a round end is";

/// Goes on unless a person pressed Stop.
fn go_on() -> Result<()> {
    if print_progress::stopped() { Err(bad("print.match", PRINT_STOPPED)) } else { Ok(()) }
}

/// Add a size of a round face, or the face to a size of its kind already there.
fn push_round(sizes: &mut Vec<Size>, what: &'static str, size: f64, face: FaceRef) {
    if !size.is_finite() || size <= 0.0 {
        return;
    }
    match sizes.iter_mut().find(|s| s.what == what && (s.size - size).abs() <= SAME_MM) {
        Some(s) => {
            if s.faces.len() <= MAX_NAMED_FACES {
                s.faces.push(face);
            }
        }
        None => sizes.push(Size { what, size, count: None, faces: vec![face], at: Vec::new(), depth: None, through: None, degrees: None }),
    }
}

/// The distances between parallel flat faces, direction by direction; returns how many.
fn plane_sizes(planes: &[([f64; 3], f64, FaceRef)], sizes: &mut Vec<Size>) -> (usize, Vec<Direction>) {
    // Directions up to sign, each with its levels (offset along it) and their faces.
    let mut directions: Vec<([f64; 3], BTreeMap<i64, (f64, Vec<FaceRef>)>)> = Vec::new();
    for (n, offset, face) in planes {
        let (dir, along) = match directions.iter().position(|(d, _)| cosine(*n, *d).abs() >= PARALLEL) {
            Some(i) => (i, if cosine(*n, directions[i].0) > 0.0 { *offset } else { -*offset }),
            None => {
                directions.push((*n, BTreeMap::new()));
                (directions.len() - 1, *offset)
            }
        };
        let levels = &mut directions[dir].1;
        let key = (along / SAME_MM).round() as i64;
        if levels.len() < MAX_LEVELS || levels.contains_key(&key) {
            let entry = levels.entry(key).or_insert((along, Vec::new()));
            if entry.1.len() < 16 {
                entry.1.push(face.clone());
            }
        }
    }
    let mut made = 0;
    let directions: Vec<Direction> = directions.into_iter().map(|(n, levels)| (n, levels.into_values().collect())).collect();
    for (_, levels) in &directions {
        let list: Vec<&(f64, Vec<FaceRef>)> = levels.iter().collect();
        for (i, a) in list.iter().enumerate() {
            for b in &list[i + 1..] {
                let d = (b.0 - a.0).abs();
                let faces: Vec<FaceRef> = a.1.iter().take(2).chain(b.1.iter().take(2)).cloned().collect();
                match sizes.iter_mut().find(|s| s.what == "distance" && (s.size - d).abs() <= SAME_MM) {
                    Some(s) => {
                        if s.faces.len() < 16 {
                            s.faces.extend(faces);
                        }
                    }
                    None => {
                        sizes.push(Size { what: "distance", size: d, count: None, faces, at: Vec::new(), depth: None, through: None, degrees: None });
                        made += 1;
                    }
                }
            }
        }
    }
    (made, directions)
}

/// How far a chamfer's angle may be from the callout's when the title block gives none, degrees.
const CHAMFER_ANGLE_TOL: f64 = 0.5;

/// A round chamfer's two round edges, each its centre and radius: both halves of one split along
/// its length have the same.
pub(super) type Ring = [([f64; 3], f64); 2];

pub(super) fn same_ring(a: &Ring, b: &Ring) -> bool {
    let same = |p: &([f64; 3], f64), q: &([f64; 3], f64)| length(minus(p.0, q.0)) <= SAME_MM && (p.1 - q.1).abs() <= SAME_MM;
    (same(&a[0], &b[0]) && same(&a[1], &b[1])) || (same(&a[0], &b[1]) && same(&a[1], &b[0]))
}

/// A chamfer face as measured.
pub(super) struct Chamfer {
    /// Each leg (mm) with the face's angle to the face it is measured along (degrees).
    pub(super) legs: [(f64, f64); 2],
    /// A point on it, on one of its long edges.
    pub(super) at: [f64; 3],
    /// A round one's two edges.
    pub(super) ring: Option<Ring>,
}

/// Add a chamfer face under each of its legs, or to a like size already there: its count is the
/// places that have it, each with a point in `at`. `again` is the other half of a place already
/// counted. Returns how many sizes are new.
fn push_chamfer(sizes: &mut Vec<Size>, chamfer: &Chamfer, again: bool, face: &FaceRef) -> usize {
    let mut made = 0;
    for (k, &(leg, degrees)) in chamfer.legs.iter().enumerate() {
        if !(leg.is_finite() && leg > SAME_MM && degrees.is_finite()) {
            continue;
        }
        let like = |(l, d): (f64, f64)| (l - leg).abs() <= SAME_MM && (d - degrees).abs() <= 1e-6;
        // Both legs of a 45° one are one size: the face goes on it once.
        if k > 0 && like(chamfer.legs[0]) {
            continue;
        }
        match sizes.iter_mut().find(|s| s.what == "chamfer" && s.degrees.is_some_and(|d| like((s.size, d)))) {
            Some(s) => {
                if s.faces.len() <= MAX_NAMED_FACES {
                    s.faces.push(face.clone());
                }
                if !again {
                    s.count = s.count.map(|n| n + 1);
                    if s.at.len() < MAX_CHAMFER_PLACES {
                        s.at.push(chamfer.at);
                    }
                }
            }
            None => {
                sizes.push(Size {
                    what: "chamfer",
                    size: leg,
                    count: Some(1),
                    faces: vec![face.clone()],
                    at: vec![chamfer.at],
                    depth: None,
                    through: None,
                    degrees: Some(degrees),
                });
                made += 1;
            }
        }
    }
    made
}

/// The most places of one chamfer size that keep a point (all are counted).
const MAX_CHAMFER_PLACES: usize = 16;

/// A face read as a chamfer: a slanted
/// flat face between exactly two flat faces (each leg its setback along one of them, to the line
/// where they would meet), or a cone between two round edges (its run across the axis and
/// along it). Anything else gives none. All from the faces' and edges' exact geometry.
pub(super) fn chamfer_of(body: &solidcraft_kernel::Body, face: usize) -> Option<Chamfer> {
    let topo = body.topology();
    let loops = topo.face_edge_loops(face)?;
    let edges: Vec<usize> = loops.iter().flatten().map(|(e, _)| *e as usize).take(64).collect();
    match solidcraft_kernel::face_surface(body, face) {
        Some(FaceSurface::Plane { normal, .. }) => {
            let nc = arr(normal.into());
            // The flat faces beside it that it is slanted to: normal, offset, a point on the edge between.
            let mut sides: Vec<([f64; 3], f64, [f64; 3])> = Vec::new();
            for &e in &edges {
                for other in topo.edge_faces(e) {
                    if other == face {
                        continue;
                    }
                    let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(body, other) else { continue };
                    let n = arr(normal.into());
                    let c = cosine(nc, n).abs();
                    if c <= ACROSS || c >= PARALLEL {
                        continue;
                    }
                    let offset = affine::distance_along([0.0; 3], n, arr(point));
                    if sides.iter().any(|(m, o, _)| cosine(*m, n) >= PARALLEL && (o - offset).abs() <= SAME_MM) {
                        continue;
                    }
                    let Some(curve) = body.edge_curve(e) else { continue };
                    let [t0, t1] = curve.interval();
                    let Some(at) = curve.point(0.5 * (t0 + t1)) else { continue };
                    sides.push((n, offset, arr(at)));
                }
            }
            let [(na, oa, pa), (nb, ob, pb)] = sides[..] else { return None };
            let between = solidcraft_kernel::angle_between_deg(na, nb);
            let sin = cad_geom::det::sin(between.to_radians());
            if !(sin > ACROSS) {
                return None;
            }
            // Each leg: from the chamfer's edge on one face to the other face's plane, along the first.
            let leg_a = (affine::distance_along([0.0; 3], nb, pa) - ob).abs() / sin;
            let leg_b = (affine::distance_along([0.0; 3], na, pb) - oa).abs() / sin;
            let legs = [(leg_a, solidcraft_kernel::angle_between_deg(nc, na)), (leg_b, solidcraft_kernel::angle_between_deg(nc, nb))];
            Some(Chamfer { legs, at: pa, ring: None })
        }
        Some(FaceSurface::Cone { axis, half_angle, .. }) => {
            let axis = arr(axis.into());
            let mut rims: Vec<([f64; 3], f64)> = Vec::new();
            let mut on_rim = None;
            for &e in &edges {
                let Some(curve) = body.edge_curve(e) else { continue };
                if let solidcraft_kernel::EdgeCurveKind::Circle { center, radius, .. } = curve.kind() {
                    let center = arr(center);
                    let [t0, t1] = curve.interval();
                    on_rim = on_rim.or_else(|| curve.point(0.5 * (t0 + t1)).map(arr));
                    if !rims.iter().any(|(c, r)| length(minus(*c, center)) <= SAME_MM && (r - radius).abs() <= SAME_MM) {
                        rims.push((center, radius));
                    }
                }
            }
            let [(ca, ra), (cb, rb)] = rims[..] else { return None };
            let across = (ra - rb).abs();
            let along = affine::distance_along(ca, axis, cb).abs();
            if !(across > SAME_MM && along > SAME_MM) {
                return None;
            }
            let half = half_angle.to_degrees();
            // Across the axis it runs along the end face, at 90° less the half angle to it; along
            // the axis, along the round face, at the half angle.
            Some(Chamfer { legs: [(across, 90.0 - half), (along, half)], at: on_rim?, ring: Some([(ca, ra), (cb, rb)]) })
        }
        _ => None,
    }
}

/// The most round edges read for lengths.
const MAX_RIMS: usize = 20_000;

/// Lengths to round edges where no flat face is: a round edge (its centre and axis) whose axis
/// runs along a direction of flat faces sits at a level along it; from each such level not on a
/// flat face's, to every flat level and every other such level (a pin's length to where its
/// taper starts). Returns how many.
fn rim_sizes(directions: &[Direction], rims: &[([f64; 3], [f64; 3])], sizes: &mut Vec<Size>) -> usize {
    let mut made = 0;
    for (n, levels) in directions {
        let mut own: BTreeMap<i64, (f64, [f64; 3])> = BTreeMap::new();
        for (center, axis) in rims {
            if cosine(*axis, *n).abs() < PARALLEL {
                continue;
            }
            let along = affine::distance_along([0.0; 3], *n, *center);
            if !along.is_finite() || levels.iter().any(|(l, _)| (l - along).abs() <= POSITION_KEY_MM) {
                continue;
            }
            if own.len() < MAX_LEVELS {
                own.entry((along / POSITION_KEY_MM).round() as i64).or_insert((along, *center));
            }
        }
        // Each length says where it starts: the round edge's centre (both, between two edges).
        let own: Vec<(f64, [f64; 3])> = own.into_values().collect();
        for (i, (a, from)) in own.iter().enumerate() {
            let to_planes = levels.iter().map(|(l, faces)| (*l, faces.iter().take(2).cloned().collect::<Vec<_>>(), vec![*from]));
            let to_rims = own[i + 1..].iter().map(|(l, to)| (*l, Vec::new(), vec![*from, *to]));
            for (b, faces, at) in to_planes.chain(to_rims) {
                let d = (b - a).abs();
                if !d.is_finite() || d <= SAME_MM {
                    continue;
                }
                match sizes.iter_mut().find(|s| s.what == "edge_distance" && (s.size - d).abs() <= SAME_MM) {
                    Some(s) => {
                        if s.faces.len() < 16 {
                            s.faces.extend(faces);
                        }
                        if s.at.len() < 16 {
                            s.at.extend(at);
                        }
                    }
                    None => {
                        sizes.push(Size { what: "edge_distance", size: d, count: None, faces, at, depth: None, through: None, degrees: None });
                        made += 1;
                    }
                }
            }
        }
    }
    made
}

/// A direction of flat faces with its levels (offset along it, faces there), low to high.
type Direction = ([f64; 3], Vec<(f64, Vec<FaceRef>)>);

/// A hole's entry point and axis.
struct HolePoint {
    at: [f64; 3],
    axis: [f64; 3],
}

/// A vector's length, through the kernel.
fn length(v: [f64; 3]) -> f64 {
    affine::unit_axis_direction(v, 0.0).map_or(0.0, |u| affine::distance_along([0.0; 3], u, v).abs())
}

fn minus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// How far `p` is from the line through `origin` along unit `axis`.
fn off_line(p: [f64; 3], origin: [f64; 3], axis: [f64; 3]) -> f64 {
    let v = minus(p, origin);
    let along = affine::distance_along([0.0; 3], axis, v);
    length(minus(v, [axis[0] * along, axis[1] * along, axis[2] * along]))
}

/// Where holes are: each hole's centre from every flat level across its axis (an ordinate or a
/// location from a face), the spacing between holes along those directions and straight across,
/// and the diameter of the circle a hole sits on round a round face's axis (a bolt circle). All
/// from the holes' exact centres and the faces' exact planes and axes. Returns how many.
fn position_sizes(directions: &[Direction], holes: &[HolePoint], axes: &[([f64; 3], [f64; 3], FaceRef)], sizes: &mut Vec<Size>) -> usize {
    // Each round face's line once.
    let mut lines: Vec<&([f64; 3], [f64; 3], FaceRef)> = Vec::new();
    for a in axes {
        if !lines.iter().any(|b| cosine(a.1, b.1).abs() >= PARALLEL && off_line(a.0, b.0, b.1) <= SAME_MM) {
            lines.push(a);
        }
    }
    let mut found: BTreeMap<(&'static str, i64), Size> = BTreeMap::new();
    let mut add = |what: &'static str, size: f64, at: &[[f64; 3]], faces: &[FaceRef]| {
        if !size.is_finite() || size <= SAME_MM || found.len() >= MAX_POSITION_SIZES {
            return;
        }
        let key = (what, (size / POSITION_KEY_MM).round() as i64);
        let entry = found.entry(key).or_insert_with(|| Size {
            what,
            size,
            count: None,
            faces: Vec::new(),
            at: Vec::new(),
            depth: None,
            through: None,
            degrees: None,
        });
        for p in at {
            if entry.at.len() < 16 && !entry.at.iter().any(|q| length(minus(*p, *q)) <= SAME_MM) {
                entry.at.push(*p);
            }
        }
        for f in faces {
            if entry.faces.len() < 8 && !entry.faces.contains(f) {
                entry.faces.push(f.clone());
            }
        }
    };
    // Across a hole's axis only: along it, the entry point says nothing about where the hole is.
    let across = |h: &HolePoint, n: [f64; 3]| cosine(h.axis, n).abs() < ACROSS;
    for (n, levels) in directions {
        let placed: Vec<(&HolePoint, f64)> =
            holes.iter().filter(|h| across(h, *n)).map(|h| (h, affine::distance_along([0.0; 3], *n, h.at))).collect();
        for (i, (h, a)) in placed.iter().enumerate() {
            for (level, faces) in levels {
                add("hole_to_face", (a - level).abs(), &[h.at], &faces[..faces.len().min(2)]);
            }
            for (h2, b) in &placed[i + 1..] {
                add("hole_spacing", (a - b).abs(), &[h.at, h2.at], &[]);
            }
        }
    }
    for (i, h) in holes.iter().enumerate() {
        for h2 in &holes[i + 1..] {
            if cosine(h.axis, h2.axis).abs() >= PARALLEL {
                // Straight across, square to the axes.
                add("hole_spacing", off_line(h2.at, h.at, h.axis), &[h.at, h2.at], &[]);
            }
        }
    }
    // Round parts: a hole's centre from a round face's axis, along each face direction and the
    // model's own axes square to it (an ordinate from the centre line).
    let mut frame: Vec<[f64; 3]> = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    frame.extend(directions.iter().map(|(n, _)| *n));
    for (origin, axis, face) in &lines {
        for h in holes.iter().filter(|h| cosine(h.axis, *axis).abs() >= HOLE_PARALLEL) {
            let mut seen: Vec<[f64; 3]> = Vec::new();
            for d in frame.iter().filter(|d| cosine(**d, *axis).abs() < ACROSS) {
                if seen.iter().any(|e| cosine(*e, *d).abs() >= PARALLEL) {
                    continue;
                }
                seen.push(*d);
                add("hole_from_axis", affine::distance_along(*origin, *d, h.at).abs(), &[h.at], std::slice::from_ref(face));
            }
        }
    }
    // Keys round to POSITION_KEY_MM: two sizes of one kind either side of a rounding boundary are one.
    let mut merged: Vec<Size> = Vec::new();
    for size in found.into_values() {
        match merged.last_mut() {
            Some(m) if m.what == size.what && (size.size - m.size).abs() <= POSITION_KEY_MM => {
                for p in size.at {
                    if m.at.len() < 16 && !m.at.iter().any(|q| length(minus(p, *q)) <= SAME_MM) {
                        m.at.push(p);
                    }
                }
                for f in size.faces {
                    if m.faces.len() < 8 && !m.faces.contains(&f) {
                        m.faces.push(f);
                    }
                }
            }
            _ => merged.push(size),
        }
    }
    let mut made = merged.len();
    sizes.extend(merged);
    // Bolt circles: two or more holes the same distance from one round face's axis.
    for (origin, axis, face) in lines {
        // Radii low to high, grouped while each is within SAME_MM of the one before.
        let mut radii: Vec<(f64, [f64; 3])> = holes
            .iter()
            .filter(|h| cosine(h.axis, *axis).abs() >= HOLE_PARALLEL)
            .map(|h| (off_line(h.at, *origin, *axis), h.at))
            .filter(|(r, _)| *r > SAME_MM)
            .collect();
        radii.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut circles: Vec<(f64, Vec<[f64; 3]>)> = Vec::new();
        let mut last = f64::NEG_INFINITY;
        for (r, at) in radii {
            match circles.last_mut() {
                Some(c) if r - last <= SAME_MM => c.1.push(at),
                _ => circles.push((r, vec![at])),
            }
            last = r;
        }
        for (r, at) in circles {
            if at.len() >= 2 && sizes.len() < MAX_POSITION_SIZES {
                let size = 2.0 * r;
                sizes.push(Size {
                    what: "bolt_circle",
                    size,
                    count: Some(at.len()),
                    faces: vec![face.clone()],
                    at: at.into_iter().take(16).collect(),
                    depth: None,
                    through: None,
                    degrees: None,
                });
                made += 1;
            }
        }
    }
    made
}

/// The angles between flat faces that are not parallel or square; returns how many.
fn plane_angles(planes: &[([f64; 3], f64, FaceRef)], sizes: &mut Vec<Size>) -> usize {
    let mut made = 0;
    let mut normals: Vec<([f64; 3], FaceRef)> = Vec::new();
    for (n, _, face) in planes {
        if !normals.iter().any(|(m, _)| cosine(*n, *m) >= PARALLEL) && normals.len() < 200 {
            normals.push((*n, face.clone()));
        }
    }
    for (i, (a, fa)) in normals.iter().enumerate() {
        for (b, fb) in &normals[i + 1..] {
            let deg = solidcraft_kernel::angle_between_deg(*a, *b);
            for angle in [deg, 180.0 - deg] {
                if angle > 1e-6
                    && (angle - 90.0).abs() > 1e-6
                    && angle < 180.0 - 1e-6
                    && !sizes.iter().any(|s| s.what == "angle" && (s.size - angle).abs() <= 1e-6)
                {
                    sizes.push(Size {
                        what: "angle",
                        size: angle,
                        count: None,
                        faces: vec![fa.clone(), fb.clone()],
                        at: Vec::new(),
                        depth: None,
                        through: None,
                        degrees: None,
                    });
                    made += 1;
                }
            }
        }
    }
    made
}

/// How many of `rows` have a size of the model within their limits.
fn fitting(rows: &[MatchRow]) -> usize {
    rows.iter().filter(|r| matches!(r.status.as_str(), "matched" | "several")).count()
}

/// The print's unit: brackets after values in the other unit, else what its notes say, else inch.
fn units_of(params: &PrintMatchParams) -> (&'static str, &'static str) {
    let (mut inch_first, mut mm_first) = (0, 0);
    for c in &params.callouts {
        if let (Some(v), Some(b)) = (c.value, c.bracketed)
            && v > 0.0
        {
            let ratio = b / v;
            if (ratio / MM_PER_INCH - 1.0).abs() < 0.02 {
                inch_first += 1;
            } else if (ratio * MM_PER_INCH - 1.0).abs() < 0.02 {
                mm_first += 1;
            }
        }
    }
    if inch_first != mm_first {
        return (if inch_first > mm_first { "in" } else { "mm" }, "bracketed");
    }
    let text = params.callouts.iter().flat_map(|c| &c.lines).map(|l| l.to_ascii_uppercase()).collect::<Vec<_>>().join(" ");
    if text.contains("METRIC (PRIMARY)") || text.contains("IN MILLIMETERS") || text.contains("ARE IN MM") {
        return ("mm", "note");
    }
    // A tolerance table headed for one unit only.
    if text.contains("METRIC LIMITS") && !text.contains("INCH") {
        return ("mm", "note");
    }
    if text.contains("IN INCHES") || text.contains("INCH (PRIMARY)") {
        return ("in", "note");
    }
    ("in", "default")
}

/// A thread's major diameter in mm from its designation: M6x1, 1/4-20, #10-32, 1-8 UNC.
fn major_mm(thread: &str) -> Option<f64> {
    let t = thread.trim().to_ascii_uppercase();
    if let Some(rest) = t.strip_prefix('M') {
        return rest.split(['X', ' ']).next()?.parse::<f64>().ok();
    }
    if let Some(rest) = t.strip_prefix('#') {
        let n: f64 = rest.split('-').next()?.parse().ok()?;
        return Some((0.060 + 0.013 * n) * MM_PER_INCH);
    }
    let size = t.split('-').next()?.trim();
    let inch = match size.split_once('/') {
        Some((a, b)) => a.parse::<f64>().ok()? / b.parse::<f64>().ok().filter(|b| *b > 0.0)?,
        None => size.parse::<f64>().ok()?,
    };
    Some(inch * MM_PER_INCH)
}

/// The unit one callout is in: the print's, unless its own words name the other ("Ø5.0 MM").
pub(crate) fn callout_scale(c: &crate::schema::print_match::CalloutIn, print_scale: f64) -> f64 {
    said_scale(&c.lines, c.bracketed.is_some(), print_scale)
}

/// Half the last place a value with no tolerance is written to, in its own unit: 1.050 is read as
/// anything that rounds to it.
pub(super) fn as_written(places: Option<i32>, angle: bool) -> f64 {
    0.5 * cad_geom::det::powi(10.0, -places.unwrap_or(if angle { 0 } else { 3 }))
}

/// The scale of the unit a callout's words name, else the print's; one with the other unit in
/// brackets is in the print's.
pub(super) fn said_scale(lines: &[String], bracketed: bool, print_scale: f64) -> f64 {
    let words: Vec<String> = lines
        .iter()
        .flat_map(|l| l.split_whitespace())
        .map(|w| w.trim_matches(|ch: char| !ch.is_ascii_alphanumeric()).to_ascii_uppercase())
        .collect();
    if !bracketed && words.iter().any(|w| w == "MM") {
        1.0
    } else if !bracketed && words.iter().any(|w| w == "IN" || w == "INCH") {
        MM_PER_INCH
    } else {
        print_scale
    }
}

/// The one size a callout means when the sizes within its limits differ only by where they are:
/// those with the hole note's count, if any have it; of those, the ones that read as written (they
/// round to the printed value: 36.8347 for "36.83", not 36.7777), if any do; and all of what is
/// left one size. The first of them (its index in `found`) and how many of its kind there are.
fn same_size(found: &[(usize, Candidate, Vec<String>)], c: &crate::schema::print_match::CalloutIn, value: f64, scale: f64) -> Option<(usize, usize)> {
    let mut pool: Vec<usize> = found.iter().enumerate().filter(|(_, (_, f, _))| f.within).map(|(i, _)| i).collect();
    if let ("hole" | "thread" | "chamfer", Some(n)) = (c.kind.as_str(), c.count) {
        let counted: Vec<usize> = pool.iter().copied().filter(|i| found[*i].1.count == Some(n as usize)).collect();
        if !counted.is_empty() {
            pool = counted;
        }
    }
    if let (Some(places), false, false, None) = (c.places, c.fraction, c.kind == "thread", c.limits) {
        let half = 0.5 * cad_geom::det::powi(10.0, -i32::from(places)) * callout_scale(c, scale) + LIMIT_SLACK_MM;
        let written: Vec<usize> = pool.iter().copied().filter(|i| (found[*i].1.size - value).abs() <= half).collect();
        if !written.is_empty() {
            pool = written;
        }
    }
    let first = *pool.first()?;
    // A hole and its own round face are one place: only sizes of the first's kind are counted.
    let places = pool.iter().filter(|i| found[**i].1.what == found[first].1.what).count();
    pool.iter().all(|i| (found[*i].1.size - found[first].1.size).abs() <= SAME_SIZE_MM).then_some((first, places))
}

/// A model length as the row's words say it, in the design's units.
pub(super) fn length_said(mm: f64, design_units: &str) -> String {
    solidcraft_doc::display_units::format_length(mm, design_units, 3)
}

fn match_one(
    c: &crate::schema::print_match::CalloutIn,
    sizes: &[Size],
    scale: f64,
    units: &str,
    defaults: &[&crate::schema::print_match::DefaultIn],
    design_units: &str,
) -> MatchRow {
    let length = |mm: f64| length_said(mm, design_units);
    let mut row = MatchRow {
        number: c.number,
        kind: c.kind.clone(),
        status: "not_a_size".to_owned(),
        value_mm: None,
        limits_mm: None,
        limits_from: None,
        candidates: Vec::new(),
        notes: Vec::new(),
    };
    if c.place != "drawing" && c.kind != "tolerance_note" {
        row.notes.push(format!("it is in the {}, not on the part's views", c.place.replace('_', " ")));
        return row;
    }
    let kinds: &[&str] = match c.kind.as_str() {
        "hole" => &["hole", "counterbore", "countersink", "diameter"],
        "dimension" if c.diameter_sign => &["hole", "diameter", "counterbore", "countersink", "bolt_circle"],
        "dimension" => &["distance", "edge_distance", "diameter", "hole", "hole_to_face", "hole_spacing", "hole_from_axis", "bolt_circle"],
        "radius" => &["radius"],
        "angle" => &["angle"],
        "thread" => &["hole"],
        "chamfer" => &["chamfer"],
        _ => return row,
    };
    let angle = c.kind == "angle";
    // The value and its limits, mm (degrees for an angle).
    let (value, limits, from) = if c.kind == "thread" {
        let Some(major) = c.thread.as_deref().and_then(major_mm) else {
            row.status = "unmatched".to_owned();
            row.notes.push("the thread's size could not be read".to_owned());
            return row;
        };
        row.notes.push("a tapped hole may be modelled at its tap drill, its minor or its major diameter: matched loosely".to_owned());
        (major, [0.7 * major, 1.05 * major], "thread")
    } else {
        let k = if angle { 1.0 } else { callout_scale(c, scale) };
        if k != scale && !angle {
            row.notes.push(format!("read in {}, as the callout says", if k == 1.0 { "mm" } else { "inches" }));
        }
        if let Some([low, high]) = c.limits {
            let (low, high) = (low.min(high) * k, high.max(low) * k);
            ((low + high) / 2.0, [low, high], "callout")
        } else {
            let Some(v) = (if angle { c.degrees.or(c.value) } else { c.radius.or(c.value) }) else {
                row.status = "unmatched".to_owned();
                row.notes.push("no value was read from it".to_owned());
                return row;
            };
            let value = v * k;
            let (dev, from) = match c.deviations {
                Some([up, low]) => ([low.min(up) * k, up.max(low) * k], "callout"),
                None => {
                    let default = if angle {
                        defaults.iter().find(|d| d.angular).map(|d| d.tolerance)
                    } else if c.fraction {
                        defaults.iter().find(|d| d.fractional).map(|d| d.tolerance)
                    } else if c.places == Some(0) {
                        // A whole number: an inch print's fraction tolerance, else the default
                        // with the fewest places.
                        let fewest = defaults
                            .iter()
                            .filter(|d| !d.angular && !d.fractional && d.places.is_some_and(|p| p > 0))
                            .map(|d| d.places)
                            .min()
                            .flatten();
                        let decimal =
                            defaults.iter().filter(|d| !d.angular && !d.fractional && d.places == fewest && fewest.is_some()).map(|d| d.tolerance);
                        let decimal = if units == "in" { decimal.reduce(f64::min) } else { decimal.reduce(f64::max) };
                        let fraction = defaults.iter().find(|d| d.fractional).map(|d| d.tolerance);
                        if k == MM_PER_INCH { fraction.or(decimal) } else { decimal }
                    } else {
                        // Where an inch column and a metric column give the same places, the unit picks.
                        let same: Vec<f64> = defaults
                            .iter()
                            .filter(|d| !d.angular && !d.fractional && d.places == c.places && c.places.is_some())
                            .map(|d| d.tolerance)
                            .collect();
                        if units == "in" { same.iter().copied().reduce(f64::min) } else { same.iter().copied().reduce(f64::max) }
                    };
                    match default {
                        Some(t) => ([-t * k, t * k], "title_block"),
                        None => {
                            let half = as_written(c.places.map(i32::from), angle) * k;
                            ([-half, half], "as_written")
                        }
                    }
                }
            };
            (value, [value + dev[0], value + dev[1]], from)
        }
    };
    if c.kind == "dimension" && value.abs() <= SAME_MM && c.limits.is_none() {
        row.notes.push("an ordinate's zero: the place the others are measured from".to_owned());
        return row;
    }
    row.value_mm = Some(value);
    row.limits_mm = Some(limits);
    row.limits_from = Some(from.to_owned());
    let width = (limits[1] - limits[0]).max(1e-6);
    // A chamfer's angle ("C" alone is 45°) must agree with the face's, from either side.
    let chamfer_angle = (c.kind == "chamfer").then(|| {
        let tol = defaults.iter().find(|d| d.angular).map_or(CHAMFER_ANGLE_TOL, |d| d.tolerance.abs().max(CHAMFER_ANGLE_TOL));
        (c.degrees.unwrap_or(45.0), tol)
    });
    // Each with its rank and what there is to say about it: said only when it is the one chosen,
    // or when none is.
    let mut found: Vec<(usize, Candidate, Vec<String>)> = Vec::new();
    for s in sizes {
        let Some(rank) = kinds.iter().position(|k| *k == s.what) else { continue };
        if let (Some((want, tol)), Some(have)) = (chamfer_angle, s.degrees)
            && (want - have).abs().min((want - (90.0 - have)).abs()) > tol + 1e-9
        {
            continue;
        }
        let off = s.size - value;
        let within = s.size >= limits[0] - LIMIT_SLACK_MM && s.size <= limits[1] + LIMIT_SLACK_MM;
        if !within && off.abs() > NEAR_WIDTHS * width {
            continue;
        }
        let mut cand = Candidate {
            what: s.what.to_owned(),
            size: s.size,
            off,
            within,
            count: s.count,
            // One that may be on several places names them all: each gets its sub-number.
            faces: s.faces.iter().take(if matches!(s.what, "chamfer" | "radius" | "diameter") { MAX_NAMED_FACES + 1 } else { 8 }).cloned().collect(),
            at: s.at.clone(),
            degrees: s.degrees,
        };
        let mut said = Vec::new();
        if let ("hole" | "thread" | "chamfer", Some(want), Some(have)) = (c.kind.as_str(), c.count, s.count)
            && want as usize != have
            && cand.within
        {
            let these = if c.kind == "chamfer" { "chamfers" } else { "holes" };
            said.push(format!("the print calls out {want}, the model has {have} {these} of {}", length(s.size)));
        }
        if c.kind == "hole" || c.kind == "thread" {
            if c.thru && s.through == Some(false) && s.what == "hole" {
                if c.kind == "thread" {
                    // Tapped holes are often modelled blind at the tap drill's depth.
                    if cand.within {
                        said.push(format!("the print says THRU; the model's {} hole is blind", length(s.size)));
                    }
                } else {
                    cand.within = false;
                }
            }
            // A callout that names its own unit ("Ø6.0 MM X .315 DEEP" on an inch print) may mix
            // units, so its depth's unit is not known: no depth note rather than a wrong one.
            let own_unit = callout_scale(c, scale) != scale;
            if let (Some(depth), Some(have), false, false) = (c.depth, s.depth, c.thru, own_unit) {
                let want = depth * scale;
                if (have - want).abs() > width.max(0.0005 * MM_PER_INCH) {
                    said.push(format!("depth on the print {}, the model's {}", length(want), length(have)));
                }
            }
        }
        found.push((rank, cand, said));
    }
    // Within the limits first, nearest first (kind order on a tie); then the near misses.
    found.sort_by(|a, b| b.1.within.cmp(&a.1.within).then(a.1.off.abs().total_cmp(&b.1.off.abs())).then(a.0.cmp(&b.0)));
    let within: Vec<&Candidate> = found.iter().map(|(_, c, _)| c).filter(|c| c.within).collect();
    let best_rank = found.iter().filter(|(_, c, _)| c.within).map(|(r, _, _)| *r).min();
    let within_best = found.iter().filter(|(r, c, _)| c.within && Some(*r) == best_rank).count();
    // A hole or chamfer note whose count picks out one of the sizes within.
    let by_count = match (c.kind.as_str(), c.count) {
        ("hole" | "thread" | "chamfer", Some(n)) => {
            let fits: Vec<usize> =
                found.iter().enumerate().filter(|(_, (_, f, _))| f.within && f.count == Some(n as usize)).map(|(i, _)| i).collect();
            (fits.len() == 1).then(|| fits[0])
        }
        _ => None,
    };
    let near = CLEAR_SHARE * width;
    let chosen = if within.len() == 1 {
        Some(0)
    } else if within.len() > 1 && within[1].off.abs() - within[0].off.abs() >= near {
        // One is clearly nearer than the rest.
        Some(0)
    } else if let Some(i) = by_count {
        Some(i)
    } else if let Some((i, n)) = same_size(&found, c, value, scale) {
        // One size, however many places on the model have it: an answer, not a pick between equals.
        if n > 1 {
            row.notes.push(format!("{n} {SAME_SIZE_PLACES}"));
        }
        Some(i)
    } else if within_best == 1 {
        // The one of the first kind, when it is as near as the nearest.
        found.iter().position(|(r, f, _)| f.within && Some(*r) == best_rank).filter(|i| found[*i].1.off.abs() - within[0].off.abs() < near)
    } else {
        None
    };
    // A plain length with no diameter sign: a nearer hole position beats a round size's kind
    // ("6.2" from a face to a hole whose drill is 6.24).
    let round = |f: &Candidate| matches!(f.what.as_str(), "diameter" | "hole" | "counterbore" | "countersink");
    let chosen = match chosen {
        Some(i)
            if i > 0
                && c.kind == "dimension"
                && !c.diameter_sign
                && round(&found[i].1)
                && found.first().is_some_and(|(_, f, _)| f.within && POSITIONS.contains(&f.what.as_str()) && f.off.abs() < found[i].1.off.abs()) =>
        {
            Some(0)
        }
        other => other,
    };
    row.status = match (within.len(), chosen) {
        (0, _) if found.is_empty() => "unmatched",
        (0, _) => "outside",
        (_, Some(_)) => "matched",
        _ => "several",
    }
    .to_owned();
    // What is said about a hole that was not chosen would read as a fault of the one that was.
    let said = match chosen {
        Some(i) => std::mem::take(&mut found[i].2),
        None => found.iter_mut().flat_map(|(_, _, said)| std::mem::take(said)).collect(),
    };
    row.notes.extend(said);
    if !c.tolerances_left.is_empty() {
        row.notes.push(format!("{TOLERANCE_LEFT} {}, not used in this row's limits: check it by hand", c.tolerances_left.join(", ")));
    }
    if let Some(i) = chosen
        && i > 0
    {
        let pick = found.remove(i);
        found.insert(0, pick);
    }
    let within: Vec<&Candidate> = found.iter().map(|(_, c, _)| c).filter(|c| c.within).collect();
    if c.kind == "dimension"
        && !c.diameter_sign
        && within.first().is_some_and(|c| matches!(c.what.as_str(), "diameter" | "hole" | "counterbore" | "countersink"))
    {
        row.notes.push("matched a round size; the print's diameter sign may be drawn as lines".to_owned());
    }
    // A size won, but a hole position is also within the limits: say so, the person checking picks.
    if row.status == "matched"
        && !found.first().is_some_and(|(_, f, _)| POSITIONS.contains(&f.what.as_str()))
        && let Some(other) = found.iter().skip(1).find(|(_, c, _)| c.within && POSITIONS.contains(&c.what.as_str()))
    {
        row.notes.push(format!("{ALSO_POSITION} ({}) within the limits", other.1.what));
    }
    // A hole position won, but a round size is also within the limits: the same, the other way.
    if row.status == "matched"
        && found.first().is_some_and(|(_, f, _)| POSITIONS.contains(&f.what.as_str()))
        && let Some(other) = found.iter().skip(1).find(|(_, f, _)| f.within && round(f))
    {
        row.notes.push(format!("{ALSO_ROUND} ({}) within the limits", other.1.what));
    }
    row.candidates = found.into_iter().map(|(_, c, _)| c).take(MAX_CANDIDATES).collect();
    row
}
