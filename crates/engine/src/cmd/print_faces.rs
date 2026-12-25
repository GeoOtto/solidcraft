//! Where each matched callout of a print goes on the part itself: on the face it is for, at that
//! face's own depth, rather than on the flat sheet its view is drawn on (George, 2026-12-24: "I
//! would like it to actually project onto the face that it's for"; "I would kind of like all the
//! dimensions to like project onto the face they're for, even if they're showing on the reverse
//! side").
//!
//! - Across the view a callout stays where the draftsman put it, so callouts keep clear of each
//!   other as they do on the sheet; only its depth is the feature's. The far side has the same
//!   layout, read from there.
//! - A size of a round (hole, counterbore, boss, bolt circle) lies at its rim, with a leader; a
//!   hole's depth and its own size are one callout. A distance has an extension line from each of
//!   the two things it measures, which steps up to the nearer one's depth where they are not level.
//! - A round drawn from the side goes on the face it opens on, beside it.
//! - A place is given for both sides. A person looking sees one of them: `seen` has points just off
//!   the faces it is for, and the app draws a place only when they are in sight. `FARSIDE` or
//!   `NEARSIDE` alone on the print leaves the other side out.
//! - The same size at more than one place on the part is told apart by where its callout stands on
//!   the view; where that doesn't tell, nothing is given for it.
//! - Nothing is given for a callout with no single match (a note, several sizes that fit, an angle,
//!   a chamfer): the print's own picture shows it.
//!
//! All from exact faces and edges; nothing here changes the design.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use cad_geom::callout_place::{self as place, End, Place, SAME_MM, Sheet, Span, parallel};
use cad_values::Vec3;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintPlace, PrintRow};
use solidcraft_kernel::{EdgeCurveKind, FaceSurface};

use super::print_match::MAX_FACES;
use crate::schema::print_features::{PrintFacePlace, PrintFarEnd};

/// The sizes measured straight from one thing to another.
const LINEAR: [&str; 4] = ["distance", "hole_to_face", "hole_spacing", "hole_from_axis"];
/// Most places on the part one linear size is looked for at.
const MAX_SPANS: usize = 200;
/// Most rims and corners of a part looked at.
const MAX_RIMS: usize = 20_000;
/// Most points of one face's edges read.
const MAX_FACE_POINTS: usize = 384;

/// A circle edge of the part.
struct Rim {
    body: String,
    face: usize,
    circle: place::Rim,
}

/// The part's circle edges, read once for all of a print's callouts.
pub(super) struct Rims(Vec<Rim>);

thread_local! {
    /// The rims of the part looked at last: read again only when its bodies change.
    static KEPT: RefCell<Option<(Weak<ModelState>, Rc<Rims>)>> = const { RefCell::new(None) };
}

impl Rims {
    /// The rims of `st`, as kept from the last time when it is the same part.
    pub(super) fn of(st: &Arc<ModelState>) -> Rc<Self> {
        KEPT.with(|k| {
            let mut k = k.borrow_mut();
            if let Some((of, rims)) = k.as_ref()
                && of.upgrade().is_some_and(|of| Arc::ptr_eq(&of, st))
            {
                return rims.clone();
            }
            let rims = Rc::new(Self::read(st));
            *k = Some((Arc::downgrade(st), rims.clone()));
            rims
        })
    }

    fn read(st: &ModelState) -> Self {
        let mut rims = Vec::new();
        for b in &st.bodies {
            let topology = b.body.topology();
            for face in 0..b.body.face_count().min(MAX_FACES) {
                let Some(loops) = topology.face_edge_loops(face) else { continue };
                for (edge, _) in loops.iter().flatten() {
                    let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.body.edge_curve(e)) else { continue };
                    if let EdgeCurveKind::Circle { center, axis, radius, .. } = curve.kind()
                        && rims.len() < MAX_RIMS
                    {
                        rims.push(Rim { body: b.name.clone(), face, circle: place::Rim { center, axis: axis.into(), radius } });
                    }
                }
            }
        }
        Self(rims)
    }
}

/// The place or places of a row's callout on the part, `off` mm off the faces; none when the print's
/// picture shows it. `corners` are its box's on its laid view.
pub(super) fn places(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], off: f64) -> Vec<PrintFacePlace> {
    let Some(sheet) = Sheet::of(corners.map(Vec3::from)) else { return Vec::new() };
    let Some(size) = row.size.as_ref().filter(|z| matches!(z.status.as_str(), "matched" | "outside")) else { return Vec::new() };
    let Some(cand) = size.candidates.first() else { return Vec::new() };
    let round = radius_of(cand);
    // Measured between faces a person picked, it is for those and no other of its size.
    let picked = |c: &PrintCandidate| !size.by_hand || std::ptr::eq(c, cand);
    // Every round of that size: the callout's is told by where it stands.
    let alike: Vec<&PrintCandidate> =
        size.candidates.iter().filter(|c| picked(c)).filter(|c| round.zip(radius_of(c)).is_some_and(|(a, b)| (a - b).abs() <= SAME_MM)).collect();
    let own: Vec<place::Rim> = match round {
        Some(radius) => rims.0.iter().filter(|r| is_of(r, &alike, radius)).map(|r| r.circle).collect(),
        None => Vec::new(),
    };
    let sheet = if round.is_some() { place::round_sheet(&own, sheet) } else { Some(sheet) };
    let Some(sheet) = sheet else { return Vec::new() };
    let sides = sides_of(&row.text);
    [(sheet, sides.0), (sheet.from_behind(), sides.1)]
        .into_iter()
        .filter(|(_, wanted)| *wanted)
        .filter_map(|(sheet, _)| match (round, cand.what.as_str()) {
            (Some(_), _) => place::round_place(&own, sheet),
            (_, "bolt_circle") => ring_place(st, rims, cand, sheet),
            (_, what) if LINEAR.contains(&what) => {
                // The same size elsewhere on the part is told apart by where the callout stands.
                let same = size
                    .candidates
                    .iter()
                    .filter(|c| picked(c))
                    .filter(|c| LINEAR.contains(&c.what.as_str()) && (c.size - cand.size).abs() <= SAME_MM);
                let mut spans: Vec<Span> = Vec::new();
                for c in same {
                    if c.what == "distance" { flat_spans(st, c, &sheet, &mut spans) } else { position_spans(st, rims, c, &sheet, &mut spans) }
                }
                place::best_span(&sheet, &spans).and_then(|s| place::between(&sheet, s.along, &s.a, &s.b))
            }
            _ => None,
        })
        .map(|place| given(place.raised(off)))
        .collect()
}

/// The way a row's linear size runs in the model, as the view its box `corners` is on shows it, when
/// every place of that size runs the same way: the nearest alone could be another one's.
pub(super) fn runs(st: &ModelState, row: &PrintRow, corners: [[f64; 3]; 4]) -> Option<[f64; 3]> {
    let sheet = Sheet::of(corners.map(Vec3::from))?;
    let size = row.size.as_ref().filter(|z| matches!(z.status.as_str(), "matched" | "outside"))?;
    let cand = size.candidates.first().filter(|c| LINEAR.contains(&c.what.as_str()))?;
    // Measured between faces a person picked, it is for those and no other of its size.
    let meant = if size.by_hand { 1 } else { size.candidates.len() };
    let mut ways: Vec<Vec3> = Vec::new();
    for c in size.candidates.iter().take(meant).filter(|c| (c.size - cand.size).abs() <= SAME_MM) {
        // It could be a bore's diameter, which has no way of its own.
        if !LINEAR.contains(&c.what.as_str()) {
            return None;
        }
        ways_of(st, c, &sheet, &mut ways);
    }
    let first = *ways.first()?;
    ways.iter().all(|w| parallel(first, *w)).then(|| first.into())
}

/// The ways a linear size could run across the view. Unlike its places ([`position_spans`]), a hole
/// seen from the side counts: a section gives sizes to its center.
fn ways_of(st: &ModelState, cand: &PrintCandidate, sheet: &Sheet, ways: &mut Vec<Vec3>) {
    let n = sheet.toward();
    let flats: Vec<(Vec3, Vec3)> = cand
        .faces
        .iter()
        .filter_map(|f| match solidcraft_kernel::face_surface(&st.body(&f.body)?.body, f.index)? {
            FaceSurface::Plane { normal, point } => Some((Vec3::from(normal), point)).filter(|(normal, _)| place::edge_on(*normal, n)),
            _ => None,
        })
        .collect();
    // Two holes as far apart across the view as up it could be meant either way.
    let turned = Sheet { right: sheet.up, up: sheet.right, ..*sheet };
    let either = |a: Vec3, b: Vec3| [sheet, &turned].into_iter().filter_map(move |s| place::along_which(s, a, b, cand.size));
    let at = |i: usize| cand.at.iter().skip(i).map(|p| Vec3::from(*p));
    match cand.what.as_str() {
        "distance" => {
            for (i, (normal, point)) in flats.iter().enumerate() {
                let others = flats.iter().skip(i + 1).filter(|(m, _)| parallel(*normal, *m));
                ways.extend(others.filter_map(|(_, q)| place::to_face(*point, *normal, *q, cand.size)));
            }
        }
        "hole_to_face" => {
            ways.extend(flats.iter().flat_map(|(normal, point)| at(0).filter_map(|p| place::to_face(p, *normal, *point, cand.size))));
        }
        "hole_spacing" => {
            for (i, a) in at(0).enumerate() {
                ways.extend(at(i + 1).flat_map(|b| either(a, b)));
            }
        }
        _ => {
            for (origin, axis) in cand.faces.iter().filter_map(|f| axis_of(st, &f.body, f.index)) {
                ways.extend(at(0).flat_map(|p| either(place::at_depth(origin, p, axis), p)));
            }
        }
    }
}

/// A place as the command gives it.
fn given(place: Place) -> PrintFacePlace {
    let points = |lines: Vec<Vec<Vec3>>| lines.into_iter().map(|l| l.into_iter().map(Into::into).collect()).collect();
    let Sheet { right, up, middle, wide, high } = place.sheet;
    PrintFacePlace {
        right: right.into(),
        up: up.into(),
        middle: middle.into(),
        wide,
        high,
        lines: points(place.lines),
        arrows: place.arrows.into_iter().map(|a| a.map(Into::into)).collect(),
        seen: points(place.seen),
    }
}

/// The other end of each numbered hole of a row, by the hole's own rims. A blind one's is its
/// bottom, which nobody sees from behind.
pub(super) fn far_ends(rims: &Rims, row: &PrintRow) -> Vec<PrintFarEnd> {
    let what = row.size.as_ref().and_then(|z| z.candidates.first()).map(|c| c.what.as_str());
    if !matches!(what, Some("hole" | "diameter")) {
        return Vec::new();
    }
    let end = |p: &PrintPlace| {
        let own = rims.0.iter().filter(|r| p.faces.iter().any(|f| f.index == r.face && f.body == r.body)).map(|r| r.circle);
        Some(PrintFarEnd { sub: p.sub, at: place::far_end(own, p.at.into(), p.out.into())?.into() })
    };
    row.places.iter().filter(|p| p.sub > 0).filter_map(end).collect()
}

/// The radius of a round size; none for any other.
fn radius_of(cand: &PrintCandidate) -> Option<f64> {
    match cand.what.as_str() {
        "hole" | "diameter" | "counterbore" | "countersink" => Some(cand.size / 2.0),
        "radius" => Some(cand.size),
        _ => None,
    }
}

/// Whether the callout is for the side its view shows, and for the far one: `FARSIDE` or
/// `NEARSIDE` alone says one, anything else both.
fn sides_of(text: &str) -> (bool, bool) {
    let text: String = text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect();
    let (near, far) = (text.contains("NEARSIDE"), text.contains("FARSIDE"));
    (near || !far, far || !near)
}

/// Whether a rim is one of a round size: on a face it was measured on, or round a place of it.
fn is_of(rim: &Rim, alike: &[&PrintCandidate], radius: f64) -> bool {
    let of = |cand: &PrintCandidate| {
        cand.faces.iter().any(|f| f.index == rim.face && f.body == rim.body)
            || cand.at.iter().any(|at| place::on_line(rim.circle.center, Vec3::from(*at), rim.circle.axis))
    };
    (rim.circle.radius - radius).abs() <= SAME_MM && alike.iter().any(|c| of(c))
}

/// The rim of a hole at `at`, seen end on, nearest its mouth on the side looked at.
fn hole_at(rims: &Rims, cand: &PrintCandidate, at: Vec3, n: Vec3) -> Option<place::Rim> {
    let on_part = |r: &&Rim| cand.faces.is_empty() || cand.faces.iter().any(|f| f.body == r.body);
    place::outermost(rims.0.iter().filter(on_part).map(|r| r.circle).filter(|r| place::on_line(r.center, at, n)), n)
}

/// The axis of a round face: a point on it and its direction.
fn axis_of(st: &ModelState, body: &str, face: usize) -> Option<(Vec3, Vec3)> {
    match solidcraft_kernel::face_surface(&st.body(body)?.body, face)? {
        FaceSurface::Cylinder { origin, axis, .. } => Some((origin, axis.into())),
        FaceSurface::Cone { apex, axis, .. } => Some((apex, axis.into())),
        _ => None,
    }
}

fn ring_place(st: &ModelState, rims: &Rims, cand: &PrintCandidate, sheet: Sheet) -> Option<Place> {
    let n = sheet.toward();
    let (origin, _) = cand.faces.iter().filter_map(|f| axis_of(st, &f.body, f.index)).find(|(_, a)| parallel(*a, n))?;
    let holes: Vec<place::Rim> = cand.at.iter().filter_map(|at| hole_at(rims, cand, Vec3::from(*at), n)).collect();
    place::ring_place(origin, cand.size / 2.0, &holes, sheet)
}

/// A flat face's corners, and points along its curved edges.
fn face_end(st: &ModelState, body: &str, face: usize, sheet: &Sheet) -> Option<End> {
    let b = &st.body(body)?.body;
    let mut from: Vec<Vec3> = Vec::new();
    for (edge, _) in b.topology().face_edge_loops(face)?.iter().flatten() {
        let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.edge_curve(e)) else { continue };
        let [t0, t1] = curve.interval();
        let steps = if matches!(curve.kind(), EdgeCurveKind::Line) { 2 } else { 8 };
        from.extend((0..=steps).filter_map(|k| curve.point(t0 + (t1 - t0) * f64::from(k) / f64::from(steps))));
        if from.len() > MAX_FACE_POINTS {
            break;
        }
    }
    End::of_face(from, sheet)
}

fn flat_spans(st: &ModelState, cand: &PrintCandidate, sheet: &Sheet, spans: &mut Vec<Span>) {
    let n = sheet.toward();
    let flats: Vec<(&str, usize, Vec3, Vec3)> = cand
        .faces
        .iter()
        .filter_map(|f| match solidcraft_kernel::face_surface(&st.body(&f.body)?.body, f.index)? {
            // Seen side on, or this view can't show it.
            FaceSurface::Plane { normal, point } if place::edge_on(normal.into(), n) => Some((f.body.as_str(), f.index, Vec3::from(normal), point)),
            _ => None,
        })
        .collect();
    let mut ends: Vec<Option<Option<End>>> = vec![None; flats.len()];
    let mut end = |i: usize| ends.get_mut(i)?.get_or_insert_with(|| flats.get(i).and_then(|f| face_end(st, f.0, f.1, sheet))).clone();
    for (i, a) in flats.iter().enumerate() {
        for (j, b) in flats.iter().enumerate().skip(i + 1) {
            if spans.len() < MAX_SPANS
                && parallel(a.2, b.2)
                && let Some(along) = place::to_face(a.3, a.2, b.3, cand.size)
                && let (Some(from), Some(to)) = (end(i), end(j))
            {
                spans.push(Span { along, a: from, b: to });
            }
        }
    }
}

fn position_spans(st: &ModelState, rims: &Rims, cand: &PrintCandidate, sheet: &Sheet, spans: &mut Vec<Span>) {
    let n = sheet.toward();
    let holes: Vec<place::Rim> = cand.at.iter().filter_map(|at| hole_at(rims, cand, Vec3::from(*at), n)).collect();
    let full = |spans: &Vec<Span>| spans.len() >= MAX_SPANS;
    if cand.what == "hole_spacing" {
        for (i, a) in holes.iter().enumerate() {
            for b in &holes[i + 1..] {
                if !full(spans)
                    && let Some(along) = place::along_which(sheet, a.center, b.center, cand.size)
                {
                    spans.push(Span { along, a: End::of_hole(*a, sheet), b: End::of_hole(*b, sheet) });
                }
            }
        }
        return;
    }
    for f in &cand.faces {
        if cand.what == "hole_to_face" {
            let Some(FaceSurface::Plane { normal, point }) = st.body(&f.body).and_then(|b| solidcraft_kernel::face_surface(&b.body, f.index)) else {
                continue;
            };
            let normal = Vec3::from(normal);
            if !place::edge_on(normal, n) {
                continue;
            }
            let Some(face) = face_end(st, &f.body, f.index, sheet) else { continue };
            for hole in &holes {
                if !full(spans)
                    && let Some(along) = place::to_face(hole.center, normal, point, cand.size)
                {
                    spans.push(Span { along, a: End::of_hole(*hole, sheet), b: face.clone() });
                }
            }
        } else {
            let Some((origin, axis)) = axis_of(st, &f.body, f.index).filter(|(_, a)| parallel(*a, n)) else { continue };
            for hole in &holes {
                let axis_at = place::at_depth(origin, hole.center, axis);
                if !full(spans)
                    && let Some(along) = place::along_which(sheet, axis_at, hole.center, cand.size)
                {
                    spans.push(Span { along, a: End::of_axis(axis_at), b: End::of_hole(*hole, sheet) });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sides_of;

    #[test]
    fn a_callout_says_which_side_it_is_for() {
        assert_eq!(sides_of("(4) HOLES ~ FARSIDE"), (false, true));
        assert_eq!(sides_of("Ø.500 FAR SIDE"), (false, true));
        assert_eq!(sides_of("Ø.500 NEAR SIDE"), (true, false));
        assert_eq!(sides_of("2X .250 NEARSIDE & FARSIDE"), (true, true));
        assert_eq!(sides_of("Ø.500 THRU"), (true, true));
    }
}
