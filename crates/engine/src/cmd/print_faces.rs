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
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use cad_values::Vec3;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture_print::{PrintCandidate, PrintFace, PrintPlace, PrintRow};
use solidcraft_geom::prelude::*;
use solidcraft_kernel::{EdgeCurveKind, FaceSurface};

use super::print_match::MAX_FACES;
use crate::schema::print_features::{PrintFacePlace, PrintFarEnd};

/// How near a measured place or size must be to count as the same, mm.
const SAME_MM: f64 = 1e-3;
/// How far off its face a point looked for is, mm.
const OFF_MM: f64 = 0.05;
/// The sizes measured straight from one thing to another.
const LINEAR: [&str; 4] = ["distance", "hole_to_face", "hole_spacing", "hole_from_axis"];
/// Most places on the part one linear size is looked for at.
const MAX_SPANS: usize = 200;
/// How much worse than standing off to the side of what it measures a callout standing past its
/// ends is: a dimension's number is between its extension lines unless there is no room.
const PAST_ENDS: f64 = 10.0;
/// How near a leader's end is to the round it points at, as a share of the letters' height.
const AT_RIM: f64 = 0.5;
/// Most rims and corners of a part looked at.
const MAX_RIMS: usize = 20_000;
/// Most points given for one face to be seen by.
const MAX_SEEN: usize = 24;
/// Points round a rim it is seen by, and a bolt circle is drawn with.
const RIM_POINTS: usize = 8;
const RING_POINTS: usize = 64;

/// A circle edge of the part.
struct Rim {
    body: String,
    face: usize,
    center: Vec3,
    axis: Vec3,
    radius: f64,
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
                        rims.push(Rim { body: b.name.clone(), face, center, axis: axis.into(), radius });
                    }
                }
            }
        }
        Self(rims)
    }
}

/// A callout's box over the part: how its view reads, and where and how big it is there.
#[derive(Clone, Copy)]
pub(super) struct Sheet {
    right: Vec3,
    up: Vec3,
    middle: Vec3,
    wide: f64,
    high: f64,
}

impl Sheet {
    /// From its corners as read: lower left, lower right, upper right, upper left.
    pub(super) fn of(corners: [[f64; 3]; 4]) -> Option<Self> {
        let [bl, br, tr, tl] = corners.map(Vec3::from);
        let (right, up) = ((br - bl).normalized()?, (tl - bl).normalized()?);
        Some(Self { right, up, middle: bl.lerp(tr, 0.5), wide: br.dist(bl), high: tl.dist(bl) })
    }

    fn toward(&self) -> Vec3 {
        self.right.cross(self.up)
    }

    /// Half the box along `d`.
    fn half(&self, d: Vec3) -> f64 {
        (self.right.dot(d).abs() * self.wide + self.up.dot(d).abs() * self.high) * 0.5
    }

    /// The same place looked at from the other side.
    fn from_behind(self) -> Self {
        Self { right: -self.right, ..self }
    }
}

/// The place or places of a row's callout on the part; none when the print's picture shows it.
/// `leader` is the ends of its leader's lines over the part.
pub(super) fn places(st: &ModelState, rims: &Rims, row: &PrintRow, sheet: Sheet, leader: &[Vec3]) -> Vec<PrintFacePlace> {
    let Some(size) = row.size.as_ref().filter(|z| matches!(z.status.as_str(), "matched" | "outside")) else { return Vec::new() };
    let Some(cand) = size.candidates.first() else { return Vec::new() };
    let round = radius_of(cand);
    // Measured between faces a person picked, it is for those and no other of its size.
    let only = size.by_hand.then_some(0);
    let meant = if size.by_hand { 1 } else { size.candidates.len() };
    // Every round of that size: the callout's is told by where it stands.
    let alike: Vec<&PrintCandidate> =
        size.candidates.iter().take(meant).filter(|c| round.zip(radius_of(c)).is_some_and(|(a, b)| (a - b).abs() <= SAME_MM)).collect();
    let view = sheet.toward();
    let sheet = match round {
        Some(radius) => match round_sheet(rims, &alike, radius, sheet) {
            Some(sheet) => sheet,
            None => return Vec::new(),
        },
        None => sheet,
    };
    // On a sheet of the round's own the leader is not where it was drawn.
    let leader = if parallel(view, sheet.toward()) { leader } else { &[] };
    let sides = sides_of(&row.text);
    [(sheet, sides.0), (sheet.from_behind(), sides.1)]
        .into_iter()
        .filter(|(_, wanted)| *wanted)
        .filter_map(|(sheet, _)| match (round, cand.what.as_str()) {
            (Some(radius), _) => round_place(rims, &alike, radius, sheet, leader),
            (_, "bolt_circle") => ring_place(st, rims, cand, sheet),
            (_, what) if LINEAR.contains(&what) => {
                let spans = spans_of(st, rims, &size.candidates, cand.size, only, &sheet);
                best_span(&sheet, &spans).and_then(|s| between(&sheet, s.along, &s.a, &s.b))
            }
            _ => None,
        })
        .collect()
}

/// Every place on the part a linear size of these could be. The same size elsewhere is told apart by
/// where the callout stands. `only` keeps to one of them.
fn spans_of(st: &ModelState, rims: &Rims, candidates: &[PrintCandidate], size: f64, only: Option<usize>, sheet: &Sheet) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let picked = |k: usize| only.is_none_or(|o| o == k);
    let same = candidates.iter().enumerate().filter(|(k, c)| picked(*k) && LINEAR.contains(&c.what.as_str()) && (c.size - size).abs() <= SAME_MM);
    for (k, c) in same {
        let before = spans.len();
        if c.what == "distance" {
            flat_spans(st, c, sheet, &mut spans)
        } else {
            position_spans(st, rims, c, sheet, &mut spans)
        }
        spans[before..].iter_mut().for_each(|s| s.of.cand = k);
    }
    spans
}

/// The way a row's linear size runs in the model, as the view its box `corners` is on shows it, when
/// every place of that size runs the same way: the nearest alone could be another one's.
pub(super) fn runs(st: &ModelState, row: &PrintRow, corners: [[f64; 3]; 4]) -> Option<[f64; 3]> {
    let sheet = Sheet::of(corners)?;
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
            FaceSurface::Plane { normal, point } => Some((Vec3::from(normal), point)).filter(|(normal, _)| normal.dot(n).abs() <= 1e-9),
            _ => None,
        })
        .collect();
    let at = |i: usize| cand.at.iter().skip(i).map(|p| Vec3::from(*p));
    match cand.what.as_str() {
        "distance" => {
            for (i, (normal, point)) in flats.iter().enumerate() {
                let others = flats.iter().skip(i + 1).filter(|(m, _)| parallel(*normal, *m));
                ways.extend(others.filter_map(|(_, q)| to_face(*point, *normal, *q, cand.size)));
            }
        }
        "hole_to_face" => {
            ways.extend(flats.iter().flat_map(|(normal, point)| at(0).filter_map(|p| to_face(p, *normal, *point, cand.size))));
        }
        "hole_spacing" => {
            for (i, a) in at(0).enumerate() {
                ways.extend(at(i + 1).filter_map(|b| along_which(sheet, a, b, cand.size)));
            }
        }
        _ => {
            for (origin, axis) in cand.faces.iter().filter_map(|f| axis_of(st, &f.body, f.index)) {
                ways.extend(at(0).filter_map(|p| along_which(sheet, at_depth(origin, p, axis), p, cand.size)));
            }
        }
    }
}

/// The way from `at` square to a flat face through `point`, when they are `size` apart.
fn to_face(at: Vec3, normal: Vec3, point: Vec3, size: f64) -> Option<Vec3> {
    let apart = (point - at).dot(normal);
    ((apart.abs() - size).abs() <= SAME_MM).then(|| normal * apart.signum())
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
/// to one size. None where the callout doesn't tell, and for the sizes not told apart (a chamfer, an angle, a bolt circle).
pub(super) fn stands_at(st: &ModelState, rims: &Rims, row: &PrintRow, pick: Option<usize>, sheet: Sheet, leader: &[Vec3]) -> Option<Spot> {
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
        let alike: Vec<(usize, &PrintCandidate)> = size
            .candidates
            .iter()
            .enumerate()
            .filter(|(k, c)| pick.is_none_or(|p| p == *k) && radius_of(c).is_some_and(|r| (r - radius).abs() <= SAME_MM))
            .collect();
        let all: Vec<&PrintCandidate> = alike.iter().map(|(_, c)| *c).collect();
        let rim = rim_pointed_at(rims, &all, radius, &sheet, leader).or_else(|| nearest_rim(rims, &all, radius, &sheet, true))?;
        // The size the row is matched to stays when it has that place.
        let holds = |c: &PrintCandidate| is_of(rim, &[c], radius);
        let k = if holds(cand) { first } else { alike.iter().find(|(_, c)| holds(c))?.0 };
        let on_axis = |f: &PrintFace| axis_of(st, &f.body, f.index).is_some_and(|(o, a)| parallel(a, rim.axis) && on_line(o, rim.center, a));
        return spot(k, &|_, f| on_axis(f), &|_, at| on_line(Vec3::from(*at), rim.center, rim.axis));
    }
    if !LINEAR.contains(&cand.what.as_str()) {
        return None;
    }
    let spans = spans_of(st, rims, &size.candidates, cand.size, pick, &sheet);
    let of = &best_span(&sheet, &spans)?.of;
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
    if let Some(radius) = radius_of(cand) {
        let same = |(k, c): &(usize, &PrintCandidate)| pick.is_none_or(|p| p == *k) && radius_of(c).is_some_and(|r| (r - radius).abs() <= SAME_MM);
        let alike: Vec<&PrintCandidate> = size.candidates.iter().enumerate().filter(same).map(|(_, c)| c).collect();
        let mut holes: Vec<&Rim> = Vec::new();
        for rim in rims.0.iter().filter(|r| is_of(r, &alike, radius)) {
            if !holes.iter().any(|h| parallel(h.axis, rim.axis) && on_line(rim.center, h.center, h.axis)) {
                holes.push(rim);
            }
        }
        return holes.len().max(1);
    }
    // Holes one distance from a round part's axis are one place: turning the part takes one to the next.
    if !LINEAR.contains(&cand.what.as_str()) || cand.what == "hole_from_axis" {
        return 1;
    }
    // Each view sees the ones along it; one seen by two views is one place.
    let views = [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)];
    let mut found: Vec<(Vec3, [f64; 2])> = Vec::new();
    for (right, up) in views {
        let sheet = Sheet { right, up, middle: Vec3::ZERO, wide: 1.0, high: 1.0 };
        for span in spans_of(st, rims, &size.candidates, cand.size, pick, &sheet) {
            let (along, at) = span.place();
            if !found.iter().any(|(a, b)| parallel(*a, along) && at.iter().zip(b).all(|(x, y)| (x - y).abs() <= SAME_MM)) {
                found.push((along, at));
            }
        }
    }
    found.len().max(1)
}

/// The other end of each numbered hole of a row, by the hole's own rims. A blind one's is its
/// bottom, which nobody sees from behind.
pub(super) fn far_ends(rims: &Rims, row: &PrintRow) -> Vec<PrintFarEnd> {
    let what = row.size.as_ref().and_then(|z| z.candidates.first()).map(|c| c.what.as_str());
    if !matches!(what, Some("hole" | "diameter")) {
        return Vec::new();
    }
    let end = |place: &PrintPlace| {
        let (at, back) = (Vec3::from(place.at), -Vec3::from(place.out));
        let own = |r: &&Rim| place.faces.iter().any(|f| f.index == r.face && f.body == r.body) && on_line(r.center, at, r.axis);
        let far = outermost(rims.0.iter().filter(own), back)?;
        ((far.center - at).dot(back) > SAME_MM).then(|| PrintFarEnd { sub: place.sub, at: far.center.into() })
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

fn parallel(a: Vec3, b: Vec3) -> bool {
    a.dot(b).abs() >= 1.0 - 1e-9
}

/// Whether `p` is on the line through `at` along `axis`.
fn on_line(p: Vec3, at: Vec3, axis: Vec3) -> bool {
    let v = p - at;
    (v - axis * v.dot(axis)).len() <= SAME_MM
}

/// Whether a rim is one of a round size: on a face it was measured on, or round a place of it.
fn is_of(rim: &Rim, alike: &[&PrintCandidate], radius: f64) -> bool {
    let of = |cand: &PrintCandidate| {
        cand.faces.iter().any(|f| f.index == rim.face && f.body == rim.body)
            || cand.at.iter().any(|at| on_line(rim.center, Vec3::from(*at), rim.axis))
    };
    (rim.radius - radius).abs() <= SAME_MM && alike.iter().any(|c| of(c))
}

/// The sheet a round's size is put on: its own when that sees the round end on, else one facing the
/// round with the callout just outside it.
fn round_sheet(rims: &Rims, alike: &[&PrintCandidate], radius: f64, sheet: Sheet) -> Option<Sheet> {
    let mut own = rims.0.iter().filter(|r| is_of(r, alike, radius));
    let first = own.next()?;
    if std::iter::once(first).chain(own).any(|r| parallel(r.axis, sheet.toward())) {
        return Some(sheet);
    }
    // Read upright: up is the model's, or its back for a round looked down on.
    let up = if first.axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::Y };
    let up = (up - first.axis * up.dot(first.axis)).normalized()?;
    let right = up.cross(first.axis);
    // As the callout lay: its longer side along what it reads.
    let (wide, high) = (sheet.wide.max(sheet.high), sheet.wide.min(sheet.high));
    let middle = first.center + right * (radius + high * 1.5 + wide * 0.5) + up * (radius + high);
    Some(Sheet { right, up, middle, wide, high })
}

/// The outermost rim toward `n` of those on one line with it.
fn outermost<'a>(rims: impl Iterator<Item = &'a Rim>, n: Vec3) -> Option<&'a Rim> {
    rims.filter(|r| parallel(r.axis, n)).max_by(|a, b| a.center.dot(n).total_cmp(&b.center.dot(n)))
}

/// Points round a circle square to `n`, `off` toward its side.
fn round_points(center: Vec3, radius: f64, sheet: &Sheet, count: usize, off: f64) -> Vec<Vec3> {
    let lift = sheet.toward() * off;
    (0..count)
        .map(|k| {
            let (s, c) = (TAU * k as f64 / count as f64).sin_cos();
            center + (sheet.right * c + sheet.up * s) * radius + lift
        })
        .collect()
}

/// `p` moved along `n` to the depth of `to`.
fn at_depth(p: Vec3, to: Vec3, n: Vec3) -> Vec3 {
    p + n * (to - p).dot(n)
}

/// A place at the depth of `level`, with nothing drawn yet.
fn place_at(sheet: &Sheet, level: Vec3) -> PrintFacePlace {
    PrintFacePlace {
        right: sheet.right.into(),
        up: sheet.up.into(),
        middle: at_depth(sheet.middle, level, sheet.toward()).into(),
        wide: sheet.wide,
        high: sheet.high,
        lines: Vec::new(),
        arrows: Vec::new(),
        seen: Vec::new(),
    }
}

fn points(p: Vec<Vec3>) -> Vec<[f64; 3]> {
    p.into_iter().map(Into::into).collect()
}

/// A leader from a circle to the callout: its line and arrow.
fn leader(place: &mut PrintFacePlace, sheet: &Sheet, center: Vec3, radius: f64) {
    let middle = Vec3::from(place.middle);
    let Some(way) = (middle - center).normalized() else { return };
    // To the nearer end of the callout, a letter's height off it.
    let side = if (center - middle).dot(sheet.right) < 0.0 { -1.0 } else { 1.0 };
    let gap = sheet.wide.min(sheet.high) * 0.3;
    let end = middle + sheet.right * (side * (sheet.wide * 0.5 + gap));
    let from = (end - center).normalized().unwrap_or(way);
    let rim = center + from * radius;
    if (end - center).len() > radius {
        place.lines.push(points(vec![rim, end]));
        place.arrows.push([rim.into(), end.into()]);
    }
}

/// How far `p` is off a rim's axis, as the sheet sees it.
fn off_axis(rim: &Rim, p: Vec3, n: Vec3) -> f64 {
    let across = p - rim.center;
    (across - n * across.dot(n)).len()
}

/// The rim of a round size the callout's leader ends at, or inside, of those the sheet sees end on.
fn rim_pointed_at<'a>(rims: &'a Rims, alike: &[&PrintCandidate], radius: f64, sheet: &Sheet, leader: &[Vec3]) -> Option<&'a Rim> {
    let n = sheet.toward();
    let near = sheet.wide.min(sheet.high) * AT_RIM;
    // The least any of its lines' ends is off the rim, inside it or out.
    let gap = |r: &Rim| leader.iter().map(|p| off_axis(r, *p, n) - radius).filter(|d| *d <= near).map(f64::abs).min_by(f64::total_cmp);
    let own = rims.0.iter().filter(|r| parallel(r.axis, n) && is_of(r, alike, radius));
    own.filter_map(|r| Some((r, gap(r)?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(r, _)| r)
}

/// The rim of a round size its callout stands nearest to, of those the sheet sees end on. `plainly`:
/// none when another is about as near.
fn nearest_rim<'a>(rims: &'a Rims, alike: &[&PrintCandidate], radius: f64, sheet: &Sheet, plainly: bool) -> Option<&'a Rim> {
    let n = sheet.toward();
    let near = |r: &Rim| (off_axis(r, sheet.middle, n) - radius).max(0.0);
    let own = || rims.0.iter().filter(|r| parallel(r.axis, n) && is_of(r, alike, radius));
    let nearest = own().min_by(|a, b| near(a).total_cmp(&near(b)))?;
    let far = near(nearest) * 1.5 + sheet.wide.min(sheet.high) * 0.5;
    let unsure = plainly && own().any(|r| !on_line(r.center, nearest.center, n) && near(r) < far);
    (!unsure).then_some(nearest)
}

fn round_place(rims: &Rims, alike: &[&PrintCandidate], radius: f64, sheet: Sheet, leader_ends: &[Vec3]) -> Option<PrintFacePlace> {
    let n = sheet.toward();
    // The one its leader ends at on the print, else the one it stands nearest to, and its end toward us.
    let nearest = rim_pointed_at(rims, alike, radius, &sheet, leader_ends).or_else(|| nearest_rim(rims, alike, radius, &sheet, false))?;
    let own = rims.0.iter().filter(|r| parallel(r.axis, n) && is_of(r, alike, radius));
    let rim = outermost(own.filter(|r| on_line(r.center, nearest.center, n)), n)?;
    let mut place = place_at(&sheet, rim.center);
    leader(&mut place, &sheet, rim.center, radius);
    place.seen.push(points(round_points(rim.center, radius, &sheet, RIM_POINTS, OFF_MM)));
    Some(place)
}

/// The rim of a hole at `at`, seen end on, nearest its mouth on the side looked at.
fn hole_at(rims: &Rims, cand: &PrintCandidate, at: Vec3, n: Vec3) -> Option<(Vec3, f64)> {
    let on_part = |r: &&Rim| cand.faces.is_empty() || cand.faces.iter().any(|f| f.body == r.body);
    outermost(rims.0.iter().filter(on_part).filter(|r| parallel(r.axis, n) && on_line(r.center, at, n)), n).map(|r| (r.center, r.radius))
}

/// The axis of a round face: a point on it and its direction.
fn axis_of(st: &ModelState, body: &str, face: usize) -> Option<(Vec3, Vec3)> {
    match solidcraft_kernel::face_surface(&st.body(body)?.body, face)? {
        FaceSurface::Cylinder { origin, axis, .. } => Some((origin, axis.into())),
        FaceSurface::Cone { apex, axis, .. } => Some((apex, axis.into())),
        _ => None,
    }
}

fn ring_place(st: &ModelState, rims: &Rims, cand: &PrintCandidate, sheet: Sheet) -> Option<PrintFacePlace> {
    let n = sheet.toward();
    let radius = cand.size / 2.0;
    let (origin, _) = cand.faces.iter().filter_map(|f| axis_of(st, &f.body, f.index)).find(|(_, a)| parallel(*a, n))?;
    let holes: Vec<(Vec3, f64)> = cand.at.iter().filter_map(|at| hole_at(rims, cand, Vec3::from(*at), n)).collect();
    let level = holes.iter().map(|(c, _)| *c).max_by(|a, b| a.dot(n).total_cmp(&b.dot(n)))?;
    let center = at_depth(origin, level, n);
    let mut place = place_at(&sheet, level);
    let mut ring = round_points(center, radius, &sheet, RING_POINTS, 0.0);
    ring.extend(ring.first().copied());
    place.lines.push(points(ring));
    leader(&mut place, &sheet, center, radius);
    place.seen.push(holes.iter().flat_map(|(c, r)| points(round_points(*c, *r, &sheet, 3, OFF_MM))).take(MAX_SEEN).collect());
    Some(place)
}

/// One of the two things a distance is between: where it may be measured from, and its points to be
/// seen by.
#[derive(Clone)]
struct End {
    from: Vec<Vec3>,
    seen: Vec<Vec3>,
}

/// A flat face's corners, and points along its curved edges.
fn face_end(st: &ModelState, body: &str, face: usize, n: Vec3) -> Option<End> {
    let b = &st.body(body)?.body;
    let mut from: Vec<Vec3> = Vec::new();
    for (edge, _) in b.topology().face_edge_loops(face)?.iter().flatten() {
        let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.edge_curve(e)) else { continue };
        let [t0, t1] = curve.interval();
        let steps = if matches!(curve.kind(), EdgeCurveKind::Line) { 2 } else { 8 };
        from.extend((0..=steps).filter_map(|k| curve.point(t0 + (t1 - t0) * f64::from(k) / f64::from(steps))));
        if from.len() > MAX_SEEN * 16 {
            break;
        }
    }
    // Seen by its points nearest the reader first.
    let mut seen = from.clone();
    seen.sort_by(|a, b| b.dot(n).total_cmp(&a.dot(n)));
    seen.truncate(MAX_SEEN);
    (!from.is_empty()).then(|| End { from, seen: seen.into_iter().map(|p| p + n * OFF_MM).collect() })
}

fn hole_end(sheet: &Sheet, (center, radius): (Vec3, f64)) -> End {
    End { from: vec![center], seen: round_points(center, radius, sheet, RIM_POINTS, OFF_MM) }
}

/// Two things a linear size could be between, the way from one to the other.
struct Span {
    along: Vec3,
    a: End,
    b: End,
    of: SpanOf,
}

/// The size a span is one place of: which of the row's, and which of its faces and centers.
#[derive(Clone, Default)]
struct SpanOf {
    cand: usize,
    faces: Vec<usize>,
    at: Vec<usize>,
}

impl Span {
    /// What tells it from the others of its size: the way it goes and where its two ends stand along
    /// that. Two holes in line across it are one place: one dimension is for both.
    fn place(&self) -> (Vec3, [f64; 2]) {
        // One way for both senses: its first part plainly not 0 is positive.
        let back = <[f64; 3]>::from(self.along).into_iter().find(|v| v.abs() > 1e-6).is_some_and(|v| v < 0.0);
        let along = if back { -self.along } else { self.along };
        let at = |e: &End| e.from.first().map_or(0.0, |p| p.dot(along));
        let (a, b) = (at(&self.a), at(&self.b));
        (along, [a.min(b), a.max(b)])
    }

    /// Where its ends stand along it from the callout, and how far off to the side they are.
    fn stands(&self, sheet: &Sheet) -> (f64, f64, f64) {
        let across = sheet.toward().cross(self.along);
        let end = |e: &End| {
            let near = |d: Vec3| e.from.iter().map(|p| (*p - sheet.middle).dot(d)).min_by(|x, y| x.abs().total_cmp(&y.abs())).unwrap_or(0.0);
            (near(self.along), near(across).abs())
        };
        let ((a, off_a), (b, off_b)) = (end(&self.a), end(&self.b));
        (a.min(b), a.max(b), (off_a + off_b) * 0.5)
    }
}

/// The span the callout stands at on the print: between its ends, or nearest to that. None when
/// two are as good as each other, or none is near: the print's own picture shows it then.
fn best_span<'a>(sheet: &Sheet, spans: &'a [Span]) -> Option<&'a Span> {
    let score = |s: &Span| {
        let (lo, hi, off) = s.stands(sheet);
        let past = lo.max(-hi).max(0.0);
        // Past its ends by more than it is long and its own words are: not this one's.
        (past <= (hi - lo) + sheet.half(s.along) * 4.0).then_some((past * PAST_ENDS + off, lo, hi))
    };
    let scored: Vec<(&Span, (f64, f64, f64))> = spans.iter().filter_map(|s| Some((s, score(s)?))).collect();
    let (best, (least, lo, hi)) = scored.iter().min_by(|a, b| a.1.0.total_cmp(&b.1.0))?;
    let letter = sheet.wide.min(sheet.high);
    let elsewhere = |s: &Span, l: f64, h: f64| {
        // The same two ends told the other way round are the same place.
        let (l, h) = if s.along.dot(best.along) < 0.0 { (-h, -l) } else { (l, h) };
        !parallel(s.along, best.along) || (l - lo).abs() > SAME_MM || (h - hi).abs() > SAME_MM
    };
    let unsure = scored.iter().any(|(s, (other, l, h))| elsewhere(s, *l, *h) && *other < least * 1.25 + letter * 0.5);
    (!unsure).then_some(*best)
}

fn flat_spans(st: &ModelState, cand: &PrintCandidate, sheet: &Sheet, spans: &mut Vec<Span>) {
    let n = sheet.toward();
    let flats: Vec<(&str, usize, Vec3, Vec3, usize)> = cand
        .faces
        .iter()
        .enumerate()
        .filter_map(|(k, f)| match solidcraft_kernel::face_surface(&st.body(&f.body)?.body, f.index)? {
            // Seen side on, or this view can't show it.
            FaceSurface::Plane { normal, point } if Vec3::from(normal).dot(n).abs() <= 1e-9 => {
                Some((f.body.as_str(), f.index, Vec3::from(normal), point, k))
            }
            _ => None,
        })
        .collect();
    let mut ends: Vec<Option<Option<End>>> = vec![None; flats.len()];
    let mut end = |i: usize| ends.get_mut(i)?.get_or_insert_with(|| flats.get(i).and_then(|f| face_end(st, f.0, f.1, n))).clone();
    for (i, a) in flats.iter().enumerate() {
        for (j, b) in flats.iter().enumerate().skip(i + 1) {
            let apart = (b.3 - a.3).dot(a.2);
            if spans.len() < MAX_SPANS
                && parallel(a.2, b.2)
                && (apart.abs() - cand.size).abs() <= SAME_MM
                && let (Some(from), Some(to)) = (end(i), end(j))
            {
                spans.push(Span { along: a.2 * apart.signum(), a: from, b: to, of: SpanOf { faces: vec![a.4, b.4], ..SpanOf::default() } });
            }
        }
    }
}

fn position_spans(st: &ModelState, rims: &Rims, cand: &PrintCandidate, sheet: &Sheet, spans: &mut Vec<Span>) {
    let n = sheet.toward();
    let holes: Vec<(usize, (Vec3, f64))> =
        cand.at.iter().enumerate().filter_map(|(k, at)| Some((k, hole_at(rims, cand, Vec3::from(*at), n)?))).collect();
    let full = |spans: &Vec<Span>| spans.len() >= MAX_SPANS;
    if cand.what == "hole_spacing" {
        for (i, (ka, a)) in holes.iter().enumerate() {
            for (kb, b) in &holes[i + 1..] {
                if !full(spans)
                    && let Some(along) = along_which(sheet, a.0, b.0, cand.size)
                {
                    let of = SpanOf { at: vec![*ka, *kb], ..SpanOf::default() };
                    spans.push(Span { along, a: hole_end(sheet, *a), b: hole_end(sheet, *b), of });
                }
            }
        }
        return;
    }
    for (kf, f) in cand.faces.iter().enumerate() {
        let of = |k: usize| SpanOf { faces: vec![kf], at: vec![k], ..SpanOf::default() };
        if cand.what == "hole_to_face" {
            let Some(FaceSurface::Plane { normal, point }) = st.body(&f.body).and_then(|b| solidcraft_kernel::face_surface(&b.body, f.index)) else {
                continue;
            };
            let normal = Vec3::from(normal);
            if normal.dot(n).abs() > 1e-9 {
                continue;
            }
            let Some(face) = face_end(st, &f.body, f.index, n) else { continue };
            for (k, hole) in &holes {
                let apart = (point - hole.0).dot(normal);
                if !full(spans) && (apart.abs() - cand.size).abs() <= SAME_MM {
                    spans.push(Span { along: normal * apart.signum(), a: hole_end(sheet, *hole), b: face.clone(), of: of(*k) });
                }
            }
        } else {
            let Some((origin, axis)) = axis_of(st, &f.body, f.index).filter(|(_, a)| parallel(*a, n)) else { continue };
            for (k, hole) in &holes {
                let axis_at = at_depth(origin, hole.0, axis);
                if !full(spans)
                    && let Some(along) = along_which(sheet, axis_at, hole.0, cand.size)
                {
                    spans.push(Span { along, a: End { from: vec![axis_at], seen: Vec::new() }, b: hole_end(sheet, *hole), of: of(*k) });
                }
            }
        }
    }
}

/// The way from `a` to `b` a size between them is given along: the view's across or up, else
/// straight.
fn along_which(sheet: &Sheet, a: Vec3, b: Vec3, size: f64) -> Option<Vec3> {
    let n = sheet.toward();
    let d = b - a;
    let flat = d - n * d.dot(n);
    [sheet.right, sheet.up, flat.normalized()?].into_iter().find_map(|w| {
        let far = d.dot(w);
        ((far.abs() - size).abs() <= SAME_MM).then(|| w * far.signum())
    })
}

/// A distance along `along` from `a` to `b`: its dimension line through the callout, with an
/// extension line to each end, all at the depth of the nearer end.
fn between(sheet: &Sheet, along: Vec3, a: &End, b: &End) -> Option<PrintFacePlace> {
    let n = sheet.toward();
    let across = n.cross(along);
    // Measured from each end's point nearest the dimension line, the nearest to the reader of those.
    let nearest = |end: &End| {
        end.from.iter().copied().min_by(|p, q| {
            let far = |p: &Vec3| (*p - sheet.middle).dot(across).abs();
            let close = (far(p) - far(q)).abs() <= SAME_MM;
            if close { q.dot(n).total_cmp(&p.dot(n)) } else { far(p).total_cmp(&far(q)) }
        })
    };
    let (from, to) = (nearest(a)?, nearest(b)?);
    let level = if from.dot(n) >= to.dot(n) { from } else { to };
    let mut place = place_at(sheet, level);
    let middle = Vec3::from(place.middle);
    // An end's place on the dimension line.
    let on_line = |p: Vec3| middle + along * (p - middle).dot(along);
    let (start, end) = (on_line(from), on_line(to));
    let letter = sheet.wide.min(sheet.high);
    for (p, foot) in [(from, start), (to, end)] {
        let raised = at_depth(p, level, n);
        let Some(way) = (foot - raised).normalized().filter(|_| foot.dist(raised) > letter * 0.5) else { continue };
        let mut line = vec![raised, foot + way * (letter * 0.4)];
        if p.dist(raised) > SAME_MM {
            line.insert(0, p);
        }
        place.lines.push(points(line));
    }
    // The dimension line breaks for the callout, and runs out to it when it stands outside.
    let (s, e) = ((start - middle).dot(along), (end - middle).dot(along));
    let half = sheet.half(along) + letter * 0.2;
    let mut run = |from: f64, to: f64| {
        if to - from > 1e-6 {
            place.lines.push(points(vec![middle + along * from, middle + along * to]));
        }
    };
    let tail = letter * 1.5;
    // Room for an arrow on each side of the callout, or the arrows point in from outside.
    let inside = if s < -half && e > half { (-half - s).min(e - half) > letter * 0.5 } else { e - s > letter * 2.0 };
    if inside {
        if e <= -half || s >= half {
            run(s, e);
            run(e, -half);
            run(half, s);
        } else {
            run(s, e.min(-half));
            run(s.max(half), e);
        }
        place.arrows.push([start.into(), end.into()]);
        place.arrows.push([end.into(), start.into()]);
    } else {
        run(s - tail, s);
        run(e, e + tail);
        if e + tail < -half {
            run(e + tail, -half);
        }
        if s - tail > half {
            run(half, s - tail);
        }
        place.arrows.push([start.into(), (start - along * tail).into()]);
        place.arrows.push([end.into(), (end + along * tail).into()]);
    }
    place.seen = [&a.seen, &b.seen].into_iter().filter(|s| !s.is_empty()).map(|s| points(s.clone())).collect();
    Some(place)
}

#[cfg(test)]
mod tests {
    use cad_values::Vec3;

    use super::{End, Sheet, Span, SpanOf, best_span, sides_of};

    #[test]
    fn a_callout_says_which_side_it_is_for() {
        assert_eq!(sides_of("(4) HOLES ~ FARSIDE"), (false, true));
        assert_eq!(sides_of("Ø.500 FAR SIDE"), (false, true));
        assert_eq!(sides_of("Ø.500 NEAR SIDE"), (true, false));
        assert_eq!(sides_of("2X .250 NEARSIDE & FARSIDE"), (true, true));
        assert_eq!(sides_of("Ø.500 THRU"), (true, true));
    }

    /// A size read across a sheet seen from above, its number at `x`, measured between two points.
    fn callout(x: f64, y: f64) -> Sheet {
        Sheet { right: Vec3::X, up: Vec3::Y, middle: Vec3::new(x, y, 0.0), wide: 8.0, high: 3.0 }
    }

    fn span(from: f64, to: f64, y: f64) -> Span {
        let end = |x: f64| End { from: vec![Vec3::new(x, y, 0.0)], seen: Vec::new() };
        Span { along: Vec3::X, a: end(from), b: end(to), of: SpanOf::default() }
    }

    #[test]
    fn one_of_two_equal_sizes_is_the_one_the_number_stands_at_or_neither() {
        let two = [span(0.0, 40.0, 0.0), span(60.0, 100.0, 0.0)];
        let at = |x: f64, y: f64| best_span(&callout(x, y), &two).map(|s| s.a.from[0].x);
        assert_eq!(at(20.0, -15.0), Some(0.0), "between the first one's ends");
        assert_eq!(at(80.0, -15.0), Some(60.0), "between the second one's");
        assert_eq!(at(50.0, -15.0), None, "halfway between them: the print's own picture shows it");
        // The same ends told the other way round are one place, not two.
        let back = Span { along: -Vec3::X, ..span(40.0, 0.0, 0.0) };
        assert!(best_span(&callout(20.0, -15.0), &[span(0.0, 40.0, 0.0), back]).is_some());
    }
}
