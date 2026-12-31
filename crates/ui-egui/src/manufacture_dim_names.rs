//! The print dims a toolpath is on, for its name: `EM .5 Contour 43 FN` cuts the size the print
//! numbers 43. Only OK'd dims of what was picked count, so a toolpath with no picks, or on a part
//! with no print, has none.

use std::collections::BTreeSet;

use solidcraft_engine::cmd::manufacture_toolpath::parse_geometry_ref;
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture_print::{PrintCandidate, PrintFace, PrintRow};
use solidcraft_engine::doc::{ModelState, naming};
use solidcraft_kernel::affine;
use solidcraft_kernel::api::record::Vec3;
use solidcraft_kernel::{FaceSurface, face_surface};

/// The most dims a name lists; past these it has only the main one.
const MOST: usize = 3;
/// A size or a center this near is the same one, mm.
const SAME_MM: f64 = 1e-3;
/// Two directions are one when their cosine is this close to one either way.
const ALONG: f64 = 1.0 - 1e-6;

/// What a toolpath makes first: a size of the thing picked itself, then how wide it is, then how deep.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Makes {
    Own,
    Across,
    Deep,
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// What `refs` picked: bodies' faces, each edge as the faces it is between.
fn picked(st: &ModelState, refs: &[String]) -> BTreeSet<(String, usize)> {
    let mut out = BTreeSet::new();
    let mut names: Vec<(&str, _, _)> = Vec::new();
    for r in refs {
        let (Some(body), name) = parse_geometry_ref(r) else { continue };
        let Some(b) = st.body(body) else { continue };
        if !names.iter().any(|(n, ..)| *n == body) {
            names.push((body, naming::face_names(b), naming::edge_names(b)));
        }
        let Some((_, faces, edges)) = names.iter().find(|(n, ..)| *n == body) else { continue };
        if let Some(face) = faces.iter().position(|n| n == name) {
            out.insert((body.to_owned(), face));
        } else if let Some(edge) = edges.iter().position(|n| n == name) {
            out.extend(b.body.topology().edge_faces(edge).into_iter().map(|f| (body.to_owned(), f)));
        }
    }
    out
}

/// How an OK'd size of the print is made by cutting the faces `on`; `None` when it isn't. `up` is
/// the tool's way.
fn makes(st: &ModelState, size: &PrintCandidate, places: &[PrintFace], up: [f64; 3], on: &BTreeSet<(String, usize)>) -> Option<Makes> {
    let surface = |body: &str, face: usize| face_surface(&st.body(body)?.body, face);
    let faces = || size.faces.iter().chain(places).chain(size.places.iter().flat_map(|p| &p.faces));
    let touched = || faces().any(|f| on.contains(&(f.body.clone(), f.index)));
    match size.what.as_str() {
        // Where something is, not how big: a location is never what a cut makes.
        "hole_from_axis" | "hole_to_face" | "hole_spacing" | "bolt_circle" | "outline" => None,
        "distance" | "edge_distance" => {
            let deep = faces().find_map(|f| match surface(&f.body, f.index)? {
                FaceSurface::Plane { normal, .. } => Some(affine::distance_along([0.0; 3], arr(normal.into()), up).abs() >= ALONG),
                _ => None,
            });
            touched().then_some(if deep == Some(true) { Makes::Deep } else { Makes::Across })
        }
        // A hole's own size is kept by its center, not by its wall.
        _ if touched() => Some(Makes::Own),
        "hole" | "diameter" => {
            let at: Vec<[f64; 3]> = size.at.iter().copied().chain(size.places.iter().map(|p| p.at)).collect();
            let round = |(body, face): &(String, usize)| match surface(body, *face) {
                Some(FaceSurface::Cylinder { origin, axis, radius }) if (2.0 * radius - size.size).abs() <= SAME_MM => {
                    let (origin, axis) = (arr(origin), arr(axis.into()));
                    at.iter().any(|p| {
                        let far = affine::distance_along(origin, axis, *p);
                        let foot = [0, 1, 2].map(|k| origin[k] + axis[k] * far);
                        (0..3).all(|k| (foot[k] - p[k]).abs() <= SAME_MM)
                    })
                }
                _ => false,
            };
            on.iter().any(round).then_some(Makes::Own)
        }
        _ => None,
    }
}

/// How far apart a row's limits are; with none, the loosest.
fn band(row: &PrintRow) -> f64 {
    let limits = row.size.as_ref().and_then(|z| Some((z.upper? - z.lower?).abs()));
    limits.filter(|b| b.is_finite()).unwrap_or(f64::INFINITY)
}

/// The numbers of the print's dims that cutting `refs` makes, as a name says them: `43`, `43, 44`.
/// The dims of the first kind it makes; of more than three, the one with the tightest tolerance.
pub(crate) fn numbers(job: &Manufacture, st: &ModelState, up: [f64; 3], refs: &[String]) -> Option<String> {
    let okd = || job.prints.iter().flat_map(|p| &p.rows).filter(|r| r.accepted && !r.left_off);
    if refs.is_empty() || okd().next().is_none() {
        return None;
    }
    let on = picked(st, refs);
    let found: Vec<(Makes, &PrintRow)> = okd()
        .filter_map(|row| {
            let size = row.size.as_ref()?.candidates.first()?;
            let places: Vec<PrintFace> = row.places.iter().flat_map(|p| p.faces.iter().cloned()).collect();
            Some((makes(st, size, &places, up, &on)?, row))
        })
        .collect();
    let first = found.iter().map(|(m, _)| *m).min()?;
    let mut rows: Vec<&PrintRow> = found.into_iter().filter(|(m, _)| *m == first).map(|(_, r)| r).collect();
    rows.sort_by_key(|r| r.number);
    rows.dedup_by_key(|r| r.number);
    if rows.len() > MOST {
        rows = rows.into_iter().min_by(|a, b| band(a).total_cmp(&band(b))).into_iter().collect();
    }
    Some(rows.iter().map(|r| r.number.to_string()).collect::<Vec<_>>().join(", "))
}

/// `name` without the dim numbers at its end, which [`numbers`] put there.
pub(crate) fn without(name: &str) -> &str {
    let mut rest = name;
    // `43, 44`: each number, with the comma before all but the first.
    loop {
        let bare = rest.trim_end_matches(|c: char| c.is_ascii_digit());
        if bare.len() == rest.len() {
            return name;
        }
        if let Some(more) = bare.strip_suffix(", ") {
            rest = more;
        } else {
            return bare.strip_suffix(' ').unwrap_or(name);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_dim_names_tests.rs"]
mod tests;
