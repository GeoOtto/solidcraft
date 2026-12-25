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
//!   the view, and a round by where its leader ends; where that doesn't tell, nothing is given.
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
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintFace, PrintPlace, PrintRow};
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
/// picture shows it. `corners` are its box's on its laid view, `leader` the ends of its leader's lines.
pub(super) fn places(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], leader: &[Vec3], off: f64) -> Vec<PrintFacePlace> {
    let Some(sheet) = Sheet::of(corners.map(Vec3::from)) else { return Vec::new() };
    let Some(size) = row.size.as_ref().filter(|z| matches!(z.status.as_str(), "matched" | "outside")) else { return Vec::new() };
    let Some(cand) = size.candidates.first() else { return Vec::new() };
    let round = radius_of(cand);
    // Measured between faces a person picked, it is for those and no other of its size.
    let only = size.by_hand.then_some(0);
    // Every round of that size: the callout's is told by its leader, or where it stands.
    let own = round.map_or_else(Vec::new, |radius| rounds_of(rims, &size.candidates, radius, only));
    let view = sheet.toward();
    let sheet = if round.is_some() { place::round_sheet(&own, sheet) } else { Some(sheet) };
    let Some(sheet) = sheet else { return Vec::new() };
    // On a sheet of the round's own the leader is not where it was drawn.
    let leader = if parallel(view, sheet.toward()) { leader } else { &[] };
    let sides = sides_of(&row.text);
    [(sheet, sides.0), (sheet.from_behind(), sides.1)]
        .into_iter()
        .filter(|(_, wanted)| *wanted)
        .filter_map(|(sheet, _)| match (round, cand.what.as_str()) {
            (Some(_), _) => place::round_place(&own, sheet, leader),
            (_, "bolt_circle") => ring_place(st, rims, cand, sheet),
            (_, what) if LINEAR.contains(&what) => {
                let spans = Spans::of(st, rims, &size.candidates, cand.size, only, &sheet).spans;
                place::best_span(&sheet, &spans).and_then(|s| place::between(&sheet, s.along, &s.a, &s.b))
            }
            _ => None,
        })
        .map(|place| given(place.raised(off)))
        .collect()
}

/// Every place on the part a linear size could be, and what each was measured on.
#[derive(Default)]
struct Spans {
    spans: Vec<Span>,
    of: Vec<SpanOf>,
}

/// The size a span is one place of: which of the row's, and which of its faces and centers.
#[derive(Clone, Default)]
struct SpanOf {
    cand: usize,
    faces: Vec<usize>,
    at: Vec<usize>,
}

impl Spans {
    /// Those of the linear sizes of `candidates` that are `size`; `only` keeps to one of them. The
    /// same size elsewhere is told apart by where the callout stands.
    fn of(st: &ModelState, rims: &Rims, candidates: &[PrintCandidate], size: f64, only: Option<usize>, sheet: &Sheet) -> Self {
        let mut spans = Self::default();
        let picked = |k: usize| only.is_none_or(|o| o == k);
        let linear = |c: &PrintCandidate| LINEAR.contains(&c.what.as_str()) && (c.size - size).abs() <= SAME_MM;
        for (k, c) in candidates.iter().enumerate().filter(|(k, c)| picked(*k) && linear(c)) {
            let before = spans.of.len();
            if c.what == "distance" {
                flat_spans(st, c, sheet, &mut spans)
            } else {
                position_spans(st, rims, c, sheet, &mut spans)
            }
            spans.of.iter_mut().skip(before).for_each(|of| of.cand = k);
        }
        spans
    }

    fn push(&mut self, span: Span, faces: Vec<usize>, at: Vec<usize>) {
        self.spans.push(span);
        self.of.push(SpanOf { cand: 0, faces, at });
    }

    fn full(&self) -> bool {
        self.spans.len() >= MAX_SPANS
    }
}

/// The rims of every round size of `candidates` with this radius; `only` keeps to one of them.
fn rounds_of(rims: &Rims, candidates: &[PrintCandidate], radius: f64, only: Option<usize>) -> Vec<place::Rim> {
    let same = |(k, c): &(usize, &PrintCandidate)| only.is_none_or(|o| o == *k) && radius_of(c).is_some_and(|r| (r - radius).abs() <= SAME_MM);
    let alike: Vec<&PrintCandidate> = candidates.iter().enumerate().filter(same).map(|(_, c)| c).collect();
    rims.0.iter().filter(|r| is_of(r, &alike, radius)).map(|r| r.circle).collect()
}

/// The size and place a callout stands at.
pub(super) struct Spot {
    /// Which of the row's sizes.
    pub index: usize,
    /// That size with nothing but this place's faces and centers.
    pub here: PrintCandidate,
}

/// Which of a row's sizes its callout stands at on the print, and where, so a dimension made from
/// it goes there. A round's is where its `leader` ends, else the one plainly nearest. `pick` keeps
/// to one size. None where the callout doesn't tell, and for the sizes not told apart (a chamfer,
/// an angle, a bolt circle).
pub(super) fn stands_at(st: &ModelState, rims: &Rims, row: &PrintRow, pick: Option<usize>, corners: [[f64; 3]; 4], leader: &[Vec3]) -> Option<Spot> {
    let sheet = Sheet::of(corners.map(Vec3::from))?;
    let size = row.size.as_ref()?;
    // Measured between faces a person picked, it is for those and no other of its size.
    let pick = pick.or(size.by_hand.then_some(0));
    let first = pick.unwrap_or(0);
    let cand = size.candidates.get(first)?;
    let spot = |k: usize, faces: &dyn Fn(usize, &PrintFace) -> bool, at: &dyn Fn(usize, &[f64; 3]) -> bool| {
        let mut here = size.candidates.get(k)?.clone();
        here.faces = kept(here.faces, faces);
        here.at = kept(here.at, at);
        Some(Spot { index: k, here })
    };
    if let Some(radius) = radius_of(cand) {
        let own = rounds_of(rims, &size.candidates, radius, pick);
        let rim = place::rim_pointed_at(&own, &sheet, leader).or_else(|| place::nearest_rim(&own, &sheet, true))?;
        let on_rim = |p: Vec3, axis: Vec3| parallel(axis, rim.axis) && place::on_line(p, rim.center, rim.axis);
        // The size the row is matched to stays when it has that place.
        let holds = |k: &usize| rounds_of(rims, &size.candidates, radius, Some(*k)).iter().any(|r| on_rim(r.center, r.axis));
        let k = std::iter::once(first).chain((0..size.candidates.len()).filter(|k| pick.is_none_or(|p| p == *k))).find(holds)?;
        let on_axis = |f: &PrintFace| axis_of(st, &f.body, f.index).is_some_and(|(o, a)| on_rim(o, a));
        return spot(k, &|_, f| on_axis(f), &|_, at| on_rim(Vec3::from(*at), rim.axis));
    }
    if !LINEAR.contains(&cand.what.as_str()) {
        return None;
    }
    let all = Spans::of(st, rims, &size.candidates, cand.size, pick, &sheet);
    let best = place::best_span(&sheet, &all.spans)?;
    let of = all.of.get(all.spans.iter().position(|s| std::ptr::eq(s, best))?)?;
    spot(of.cand, &|i, _| of.faces.contains(&i), &|i, _| of.at.contains(&i))
}

/// The ones of `all` that are `wanted`, told by their place in it too.
fn kept<T>(all: Vec<T>, wanted: impl Fn(usize, &T) -> bool) -> Vec<T> {
    all.into_iter().enumerate().filter(|(i, x)| wanted(*i, x)).map(|(_, x)| x).collect()
}

/// How many places on the part have a row's size, as far as [`stands_at`] tells them apart: 1 for a
/// size at one place, and for the kinds it doesn't (a chamfer, an angle, a bolt circle).
pub(super) fn places_with(st: &ModelState, rims: &Rims, row: &PrintRow, pick: Option<usize>) -> usize {
    let Some(size) = row.size.as_ref() else { return 1 };
    let pick = pick.or(size.by_hand.then_some(0));
    let Some(cand) = size.candidates.get(pick.unwrap_or(0)) else { return 1 };
    let count = match radius_of(cand) {
        Some(radius) => place::count_rounds(&rounds_of(rims, &size.candidates, radius, pick)),
        // Holes one distance from a round part's axis are one place: turning the part takes one to the next.
        None if !LINEAR.contains(&cand.what.as_str()) || cand.what == "hole_from_axis" => 1,
        // Each view sees the ones along it; one seen by two views is one place.
        None => {
            let seen = Sheet::standard().into_iter().flat_map(|sheet| Spans::of(st, rims, &size.candidates, cand.size, pick, &sheet).spans);
            place::count_spans(&seen.collect::<Vec<_>>())
        }
    };
    count.max(1)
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

fn flat_spans(st: &ModelState, cand: &PrintCandidate, sheet: &Sheet, spans: &mut Spans) {
    let n = sheet.toward();
    let flats: Vec<(&str, usize, Vec3, Vec3, usize)> = cand
        .faces
        .iter()
        .enumerate()
        .filter_map(|(k, f)| match solidcraft_kernel::face_surface(&st.body(&f.body)?.body, f.index)? {
            // Seen side on, or this view can't show it.
            FaceSurface::Plane { normal, point } if place::edge_on(normal.into(), n) => {
                Some((f.body.as_str(), f.index, Vec3::from(normal), point, k))
            }
            _ => None,
        })
        .collect();
    let mut ends: Vec<Option<Option<End>>> = vec![None; flats.len()];
    let mut end = |i: usize| ends.get_mut(i)?.get_or_insert_with(|| flats.get(i).and_then(|f| face_end(st, f.0, f.1, sheet))).clone();
    for (i, a) in flats.iter().enumerate() {
        for (j, b) in flats.iter().enumerate().skip(i + 1) {
            if !spans.full()
                && parallel(a.2, b.2)
                && let Some(along) = place::to_face(a.3, a.2, b.3, cand.size)
                && let (Some(from), Some(to)) = (end(i), end(j))
            {
                spans.push(Span { along, a: from, b: to }, vec![a.4, b.4], Vec::new());
            }
        }
    }
}

fn position_spans(st: &ModelState, rims: &Rims, cand: &PrintCandidate, sheet: &Sheet, spans: &mut Spans) {
    let n = sheet.toward();
    let holes: Vec<(usize, place::Rim)> =
        cand.at.iter().enumerate().filter_map(|(k, at)| Some((k, hole_at(rims, cand, Vec3::from(*at), n)?))).collect();
    if cand.what == "hole_spacing" {
        for (i, (ka, a)) in holes.iter().enumerate() {
            for (kb, b) in &holes[i + 1..] {
                if !spans.full()
                    && let Some(along) = place::along_which(sheet, a.center, b.center, cand.size)
                {
                    spans.push(Span { along, a: End::of_hole(*a, sheet), b: End::of_hole(*b, sheet) }, Vec::new(), vec![*ka, *kb]);
                }
            }
        }
        return;
    }
    for (kf, f) in cand.faces.iter().enumerate() {
        if cand.what == "hole_to_face" {
            let Some(FaceSurface::Plane { normal, point }) = st.body(&f.body).and_then(|b| solidcraft_kernel::face_surface(&b.body, f.index)) else {
                continue;
            };
            let normal = Vec3::from(normal);
            if !place::edge_on(normal, n) {
                continue;
            }
            let Some(face) = face_end(st, &f.body, f.index, sheet) else { continue };
            for (k, hole) in &holes {
                if !spans.full()
                    && let Some(along) = place::to_face(hole.center, normal, point, cand.size)
                {
                    spans.push(Span { along, a: End::of_hole(*hole, sheet), b: face.clone() }, vec![kf], vec![*k]);
                }
            }
        } else {
            let Some((origin, axis)) = axis_of(st, &f.body, f.index).filter(|(_, a)| parallel(*a, n)) else { continue };
            for (k, hole) in &holes {
                let axis_at = place::at_depth(origin, hole.center, axis);
                if !spans.full()
                    && let Some(along) = place::along_which(sheet, axis_at, hole.center, cand.size)
                {
                    spans.push(Span { along, a: End::of_axis(axis_at), b: End::of_hole(*hole, sheet) }, vec![kf], vec![*k]);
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
