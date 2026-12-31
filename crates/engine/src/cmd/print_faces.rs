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
//!   the view, and a round by where its leader ends; where that doesn't tell, nothing is given. One
//!   that says how many it is for, and is for all of them (`4X`, `TYP`), goes on the nearest.
//! - Nothing is given for a callout with no single match (a note, several sizes that fit, an angle,
//!   a chamfer): the print's own picture shows it.
//!
//! All from exact faces and edges; nothing here changes the design.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use cad_geom::callout_place::{self as place, End, Levels, Place, SAME_MM, Sheet, Span, parallel};
use cad_values::Vec3;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture_print::{
    MAX_CANDIDATE_PARTS, MAX_ROW_CANDIDATES, PrintCandidate, PrintFace, PrintPlace, PrintRow, PrintSize, says_typical,
};
use solidcraft_geom::Vec3Geom as _;
use solidcraft_kernel::{EdgeCurveKind, FaceSurface};

use super::print_accept::limits_hold;
use super::print_match::{LIMIT_SLACK_MM, MAX_FACES, as_written};
use super::print_outline::OUTLINE;
use crate::schema::print_features::{PrintFacePlace, PrintFarEnd};

/// The sizes measured straight from one thing to another.
const LINEAR: [&str; 4] = ["distance", "hole_to_face", "hole_spacing", FROM_AXIS];
const FROM_AXIS: &str = "hole_from_axis";
const BOLT_CIRCLE: &str = "bolt_circle";
/// Two angles this close are one, degrees.
const SAME_ANGLE: f64 = 1e-6;
/// Most places on the part one linear size is looked for at.
const MAX_SPANS: usize = 400;
/// Most flat faces at one level looked at.
const MAX_AT_LEVEL: usize = 8;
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

/// The part's circle edges and flat faces, read once for all of a print's callouts.
pub(super) struct Rims {
    rims: Vec<Rim>,
    flats: Flats,
}

/// Flat faces, and how far each stands along the way it looks.
#[derive(Default)]
struct Flats {
    faces: Vec<PrintFace>,
    levels: Vec<Levels>,
}

impl Flats {
    fn of(faces: Vec<(PrintFace, Vec3, Vec3)>) -> Self {
        let levels = Levels::of(&faces.iter().map(|(_, normal, point)| (*normal, *point)).collect::<Vec<_>>());
        Self { faces: faces.into_iter().map(|(f, ..)| f).collect(), levels }
    }

    /// The ones a size was measured on.
    fn of_size(st: &ModelState, cand: &PrintCandidate) -> Self {
        Self::of(cand.faces.iter().filter_map(|f| flat(st, f.clone())).collect())
    }
}

/// A face with its normal and a point of it, when it is flat.
fn flat(st: &ModelState, face: PrintFace) -> Option<(PrintFace, Vec3, Vec3)> {
    match solidcraft_kernel::face_surface(&st.body(&face.body)?.body, face.index)? {
        FaceSurface::Plane { normal, point } => Some((face, normal.into(), point)),
        _ => None,
    }
}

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

    /// The bodies with a round whose axis goes through `at`, and its radius.
    pub(super) fn rounds_at(&self, at: [f64; 3]) -> impl Iterator<Item = (&str, f64)> {
        let through = move |r: &&Rim| place::on_line(r.circle.center, Vec3::from(at), r.circle.axis);
        self.rims.iter().filter(through).map(|r| (r.body.as_str(), r.circle.radius))
    }

    fn read(st: &ModelState) -> Self {
        let (mut rims, mut flats) = (Vec::new(), Vec::new());
        for b in &st.bodies {
            let topology = b.body.topology();
            for face in 0..b.body.face_count().min(MAX_FACES) {
                flats.extend(flat(st, PrintFace { body: b.name.clone(), index: face, name: None }));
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
        Self { rims, flats: Flats::of(flats) }
    }
}

/// The place or places of a row's callout on the part, `off` mm off the faces; none when the print's
/// picture shows it. `corners` are its box's on its laid view, `told` what the print says of where it is.
pub(super) fn places(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], told: &Told, off: f64) -> Vec<PrintFacePlace> {
    let Some(sheet) = Sheet::of(corners.map(Vec3::from)) else { return Vec::new() };
    let Some(size) = row.size.as_ref().filter(|z| matches!(z.status.as_str(), "matched" | "outside")) else { return Vec::new() };
    let Some(cand) = size.candidates.first() else { return Vec::new() };
    let round = radius_of(cand);
    let alike = Alike::same(size, None);
    // Every round of that size: the callout's is told by its leader, or where it stands.
    let own = if round.is_some() { rounds_of(rims, size, &alike) } else { Vec::new() };
    // One for all of them is right at any.
    let any = says_typical(&row.text) || usize::try_from(size.count).is_ok_and(|n| n > 1 && n >= count_rounds(own.clone()));
    let view = sheet.toward();
    let sheet = if round.is_some() { place::round_sheet(&own, sheet) } else { Some(sheet) };
    let Some(sheet) = sheet else { return Vec::new() };
    // On a sheet of the round's own the leader is not where it was drawn.
    let lines = if parallel(view, sheet.toward()) { told.lines.as_slice() } else { &[] };
    let sides = sides_of(&row.text);
    [(sheet, sides.0), (sheet.from_behind(), sides.1)]
        .into_iter()
        .filter(|(_, wanted)| *wanted)
        .filter_map(|(sheet, _)| match (round, cand.what.as_str()) {
            (Some(_), _) => place::round_place(&own, sheet, lines, any),
            (_, BOLT_CIRCLE) => ring_place(st, rims, cand, sheet),
            (_, what) if LINEAR.contains(&what) => {
                let spans = Spans::of(st, rims, size, &alike, &sheet).spans;
                // Where the print's lines end; those not read, where the callout stands.
                let span = told.span(&sheet, &spans).or_else(|| place::best_span(&sheet, &spans));
                span.and_then(|s| place::between(&sheet, s.along, &s.a, &s.b))
            }
            _ => None,
        })
        .map(|place| given(place.raised(off)))
        .collect()
}

/// What a print laid over the part says of where a callout is.
#[derive(Default)]
pub(super) struct Told {
    /// The two ends of each line of the callout: its leader, or its dimension line.
    pub lines: Vec<Vec3>,
    /// For a row counted from the print's zero, where that is.
    pub zero: place::Zero,
    /// Where its view's sizes are counted from, for one only its own line says is.
    pub by_line: place::Zero,
}

impl Told {
    fn span<'a>(&self, sheet: &Sheet, spans: &'a [Span]) -> Option<&'a Span> {
        let from = |zero| place::span_from_zero(sheet, spans, &self.lines, zero);
        place::drawn_span(sheet, spans, &self.lines).or_else(|| from(&self.zero)).or_else(|| from(&self.by_line))
    }
}

/// What a row's length could be counted from, by where its own line stands on its view. Empty where
/// that doesn't tell, or a place meant may be one not listed.
pub(super) fn counted_from(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], lines: &[Vec3]) -> Vec<place::Counted> {
    let size = row.size.as_ref().filter(|z| !z.by_hand && !row.left_off);
    let (Some(sheet), Some(size)) = (Sheet::of(corners.map(Vec3::from)), size) else { return Vec::new() };
    if lines.is_empty() {
        return Vec::new();
    }
    let all = Spans::of(st, rims, size, &Alike::as_printed(row, None), &sheet);
    if all.more { Vec::new() } else { place::counted_from(&sheet, &all.spans, lines) }
}

/// Which of a row's sizes its callout could be for.
struct Alike {
    /// Their numbers in the row, the one it is matched to first.
    sizes: Vec<usize>,
    /// The row lists only the first of its sizes, and one it leaves out could be meant too.
    cut: bool,
}

impl Alike {
    /// Those as large as the one it is matched to; `pick` keeps to one, and so do faces a person
    /// picked: it is for those and no other of its size.
    fn same(size: &PrintSize, pick: Option<usize>) -> Self {
        let sizes = match (pick.or(size.by_hand.then_some(0)), size.candidates.first()) {
            (Some(k), _) => vec![k],
            (None, Some(first)) => numbers(size, |c| (c.size - first.size).abs() <= SAME_MM),
            (None, None) => Vec::new(),
        };
        Self { sizes, cut: false }
    }

    /// Those too that read as the print has it: both 1.125 and 1.130 are "1.13". Not where several
    /// sizes fit, for a person picks one of them then.
    fn as_printed(row: &PrintRow, pick: Option<usize>) -> Self {
        let Some(size) = row.size.as_ref() else { return Self { sizes: Vec::new(), cut: false } };
        let same = Self::same(size, pick);
        let (Some(first), Some(last), Some(nominal)) = (size.candidates.first(), size.candidates.last(), size.nominal) else { return same };
        if pick.is_some() || size.by_hand || size.status == "several" {
            return same;
        }
        let off = |c: &PrintCandidate| (c.size - nominal).abs();
        let half = rounds_within(row, nominal).unwrap_or(0.0) + LIMIT_SLACK_MM;
        // Not one the print's own limits rule out, when they allow the one it is matched to.
        let holds = |c: &PrintCandidate| limits_hold(c, size).unwrap_or(true);
        let allowed = |c: &PrintCandidate| holds(c) || !holds(first);
        let sizes = numbers(size, |c| (c.size - first.size).abs() <= SAME_MM || (off(c) <= half && allowed(c)));
        // The nearest are listed first, so a full list whose last is farther off holds them all.
        let cut = size.candidates.len() >= MAX_ROW_CANDIDATES && off(last) <= half.max(off(first) + LIMIT_SLACK_MM) && allowed(last);
        Self { sizes, cut }
    }

    /// Every size the row could be for: where several fit the print's limits, all of those.
    fn fitting(row: &PrintRow) -> Self {
        let several = row.size.as_ref().filter(|z| z.status == "several" && !z.by_hand && !z.picked);
        let Some(size) = several else { return Self::as_printed(row, None) };
        let sizes = numbers(size, |c| limits_hold(c, size).unwrap_or(true));
        // Rounds are looked at as rounds only where the first is one; a full list may lack some.
        let kinds = |of: fn(&PrintCandidate) -> bool| size.candidates.iter().any(of);
        let mixed = kinds(|c| radius_of(c).is_some()) && kinds(|c| radius_of(c).is_none());
        Self { sizes, cut: mixed || size.candidates.len() >= MAX_ROW_CANDIDATES }
    }

    /// These, a list a size, the one the row is matched to first.
    fn by_size(&self, size: &PrintSize) -> Vec<Self> {
        let mut lists: Vec<(f64, Self)> = Vec::new();
        for (k, c) in self.of(size) {
            match lists.iter_mut().find(|(of, _)| (of - c.size).abs() <= SAME_MM) {
                Some((_, list)) => list.sizes.push(k),
                None => lists.push((c.size, Self { sizes: vec![k], cut: false })),
            }
        }
        lists.into_iter().map(|(_, list)| list).collect()
    }

    fn of<'a>(&'a self, size: &'a PrintSize) -> impl Iterator<Item = (usize, &'a PrintCandidate)> {
        self.sizes.iter().filter_map(|k| Some((*k, size.candidates.get(*k)?)))
    }
}

fn numbers(size: &PrintSize, wanted: impl Fn(&PrintCandidate) -> bool) -> Vec<usize> {
    size.candidates.iter().enumerate().filter(|(_, c)| wanted(c)).map(|(k, _)| k).collect()
}

/// How far off a size still rounds to a row's number as printed, mm. None where the print doesn't
/// give its places (a fraction).
fn rounds_within(row: &PrintRow, nominal_mm: f64) -> Option<f64> {
    let f = row.listed.as_ref()?;
    let places = i32::try_from(f.places?).ok()?;
    // The unit it is printed in, by its own number.
    let unit = nominal_mm / f.nominal.filter(|n| n.abs() > f64::EPSILON)?;
    Some(as_written(Some(places), false) * unit.abs())
}

/// Every place on the part a linear size could be, and what each was measured on.
#[derive(Default)]
struct Spans {
    spans: Vec<Span>,
    of: Vec<SpanOf>,
    /// There may be more places than these.
    more: bool,
}

/// The size a span is one place of: which of the row's, and its faces and centers.
#[derive(Clone, Default)]
struct SpanOf {
    cand: usize,
    faces: Vec<PrintFace>,
    at: Vec<[f64; 3]>,
    /// Beside a center line, which no size of the row's was measured from.
    beside: bool,
}

impl Spans {
    /// Those of a row's linear sizes among `alike`. Every flat face of the bodies one was found on is
    /// looked at, for a size names the first few of its places; one measured by hand keeps to its own
    /// faces.
    fn of(st: &ModelState, rims: &Rims, row: &PrintSize, alike: &Alike, sheet: &Sheet) -> Self {
        let mut spans = Self { more: alike.cut, ..Self::default() };
        for (k, c) in alike.of(row).filter(|(_, c)| is_linear(&c.what)) {
            let before = spans.of.len();
            let own = row.by_hand.then(|| Flats::of_size(st, c));
            let near = Near { st, rims, flats: own.as_ref().unwrap_or(&rims.flats), cand: c, sheet };
            match c.what.as_str() {
                "distance" => near.flat_spans(&mut spans),
                "edge_distance" => near.edge_spans(&mut spans),
                OUTLINE => near.outline_spans(&mut spans),
                "hole_to_face" => near.to_flats(&mut spans),
                _ => near.hole_spans(&mut spans),
            }
            spans.of.iter_mut().skip(before).for_each(|of| of.cand = k);
            spans.more |= !row.by_hand && c.what != "distance" && c.at.len() >= MAX_CANDIDATE_PARTS;
        }
        spans
    }

    /// With the places a hole has beside the center line of a round it goes across, which no size of
    /// the row's is measured at. Not for faces a person picked: it is for those.
    fn with_cross_holes(mut self, rims: &Rims, row: &PrintSize, alike: &Alike, sheet: &Sheet) -> Self {
        if row.by_hand {
            return self;
        }
        let rims: Vec<place::Rim> = rims.rims.iter().map(|r| r.circle).collect();
        for list in alike.by_size(row) {
            let Some((cand, c)) = list.of(row).find(|(_, c)| is_linear(&c.what)) else { continue };
            for span in place::beside_center_lines(&rims, sheet, c.size) {
                let before = self.of.len();
                self.push(span, Vec::new(), Vec::new());
                self.of.iter_mut().skip(before).for_each(|of| (of.cand, of.beside) = (cand, true));
            }
        }
        self
    }

    /// The spot of the span numbered `k`; none for one no size of the row's was measured at.
    fn spot(&self, size: &PrintSize, k: usize) -> Option<Spot> {
        let (span, of) = (self.spans.get(k)?, self.of.get(k).filter(|of| !of.beside)?);
        let here = PrintCandidate { faces: of.faces.clone(), at: of.at.clone(), ..size.candidates.get(of.cand)?.clone() };
        Some(Spot { index: of.cand, here, along: Some(span.along) })
    }

    fn push(&mut self, span: Span, faces: Vec<PrintFace>, at: Vec<[f64; 3]>) {
        if self.spans.len() >= MAX_SPANS {
            self.more = true;
            return;
        }
        self.spans.push(span);
        self.of.push(SpanOf { faces, at, ..SpanOf::default() });
    }
}

/// The rims of every round size of a row among `alike`.
fn rounds_of(rims: &Rims, size: &PrintSize, alike: &Alike) -> Vec<place::Rim> {
    let round: Vec<(&PrintCandidate, f64)> = alike.of(size).filter_map(|(_, c)| Some((c, radius_of(c)?))).collect();
    rims.rims.iter().filter(|r| round.iter().any(|(c, radius)| is_of(r, c, *radius))).map(|r| r.circle).collect()
}

/// How many rounds on the part these rims are: one axis with two of the sizes on it is two.
fn count_rounds(mut rims: Vec<place::Rim>) -> usize {
    let mut count = 0;
    while let Some(radius) = rims.first().map(|r| r.radius) {
        let (same, rest): (Vec<_>, Vec<_>) = rims.into_iter().partition(|r| (r.radius - radius).abs() <= SAME_MM);
        count += place::count_rounds(&same);
        rims = rest;
    }
    count
}

/// Where on the part a row's size is, and what its own lines on the print say of each.
#[derive(Default)]
pub(super) struct Could {
    pub places: Vec<CouldBe>,
    /// There may be more than these.
    pub cut: bool,
    /// Its place by today's rules, when the print's lines tell it: its number in `places`.
    pub told: Option<usize>,
    /// Its own lines on its view, each from the middle of its words, in letters.
    pub lines: Vec<OnSheet>,
}

/// Two points on a callout's view: across and up from the middle of its words, in the height of its
/// letters.
pub(super) type OnSheet = [[f64; 2]; 2];

fn on_sheet(sheet: &Sheet, [p, q]: [Vec3; 2]) -> OnSheet {
    let letter = sheet.wide.min(sheet.high).max(SAME_MM);
    [p, q].map(|at| [sheet.right, sheet.up].map(|way| (at - sheet.middle).dot(way) / letter))
}

/// Where a length is on its callout's view, by the points of its ends nearest to the words, and
/// whether one of its ends is where the view counts from.
fn seen_on(sheet: &Sheet, span: &Span, zeros: [&place::Zero; 2]) -> Option<(OnSheet, bool)> {
    let nearest = |end: &place::End| end.from.iter().copied().min_by(|p, q| p.dist(sheet.middle).total_cmp(&q.dist(sheet.middle)));
    let ends = [nearest(&span.a)?, nearest(&span.b)?];
    let way = <[f64; 3]>::from(span.along);
    let axis = way.iter().position(|part| part.abs() > 1.0 - 1e-9);
    let at_zero = |p: &Vec3| {
        let from = axis.and_then(|k| Some((*<[f64; 3]>::from(*p).get(k)?, k)));
        from.is_some_and(|(at, k)| zeros.iter().filter_map(|z| *z.at.get(k)?).any(|zero| (at - zero).abs() <= SAME_MM))
    };
    Some((on_sheet(sheet, ends), ends.iter().any(at_zero)))
}

/// One place of [`Could`].
pub(super) struct CouldBe {
    pub stands: Stands,
    /// The row's lines end there.
    pub drawn: bool,
    /// The row's own dimension line runs another way.
    pub elsewhere: bool,
    /// One end is what its view counts from, and its own line stands at the other.
    pub counted: bool,
    /// Only the new matching knows it: a cross hole beside a center line.
    pub beside: bool,
    /// Where it is on its callout's own view, and whether that view counts from one of its ends.
    pub seen: Option<(OnSheet, bool)>,
}

/// What tells one place from another.
#[derive(Clone, Copy)]
pub(super) enum Stands {
    /// A length: the way it goes and where its ends are along that.
    Length(Vec3, [f64; 2]),
    /// A round: a point of its axis, the way of that, and its radius.
    Round(place::Rim),
}

impl Stands {
    pub(super) fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Length(way, ends), Self::Length(also, stood)) => place::same_place(&(*way, *ends), &(*also, *stood)),
            (Self::Round(a), Self::Round(b)) => {
                (a.radius - b.radius).abs() <= SAME_MM && parallel(a.axis, b.axis) && place::on_line(a.center, b.center, b.axis)
            }
            _ => false,
        }
    }

    /// How long or how big round it is, mm.
    pub(super) fn size(&self) -> f64 {
        match self {
            Self::Length(_, [lo, hi]) => hi - lo,
            Self::Round(rim) => rim.radius * 2.0,
        }
    }
}

/// Every place on the part a row's size could be, whichever view shows it. `on` is its callout's box
/// over the part and what the print shows there. None for a size that is told no place this way (a
/// chamfer, an angle, a bolt circle).
pub(super) fn could_be(st: &ModelState, rims: &Rims, row: &PrintRow, on: Option<([[f64; 3]; 4], &Told)>) -> Option<Could> {
    let size = row.size.as_ref()?;
    let cand = size.candidates.first()?;
    let round = radius_of(cand).is_some();
    if !round && !is_linear(&cand.what) {
        return None;
    }
    let mut alike = Alike::fitting(row);
    // "2X" says which of the sizes is meant, when the part has only that one twice.
    let said = usize::try_from(size.count).unwrap_or(0);
    if said > 1
        && !alike.cut
        && places_with(st, rims, row, None) == said
        && let Some(first) = alike.by_size(size).into_iter().next()
        && places_with(st, rims, row, Some(0)) == said
    {
        alike = first;
    }
    let mut could = Could { cut: alike.cut, ..Could::default() };
    let sheet = on.and_then(|(corners, _)| Sheet::of(corners.map(Vec3::from)));
    let lines = on.map(|(_, told)| told.lines.as_slice()).unwrap_or_default();
    if !round || maybe_length(row, &alike) {
        // The drawn and counted ones are of its own view.
        if let (Some(sheet), Some((_, told))) = (&sheet, on) {
            let own = Spans::of(st, rims, size, &alike, sheet).with_cross_holes(rims, size, &alike, sheet);
            could.cut |= own.more;
            // With places left out, another could stand where its lines end, so they tell nothing,
            // and what the view counts from tells only with a line of its own at the other end: a
            // place left out with both is the same one. Not with several sizes: the one left out
            // may be the other size at that line. With sizes left out neither tells.
            let counts = !alike.cut && (!own.more || alike.by_size(size).len() == 1);
            let from = |zero: &place::Zero| {
                let zero = place::Zero { at_line: zero.at_line || own.more, ..*zero };
                place::span_from_zero(sheet, &own.spans, lines, &zero)
            };
            let drawn = place::drawn_span(sheet, &own.spans, lines).filter(|_| !own.more);
            let counted = from(&told.zero).or_else(|| from(&told.by_line)).filter(|_| counts);
            for (span, of) in own.spans.iter().zip(&own.of) {
                let is = |it: Option<&Span>| it.is_some_and(|it| std::ptr::eq(it, span));
                let elsewhere = place::drawn_another_way(sheet, lines, span.along);
                could.add_length(CouldBe {
                    drawn: is(drawn),
                    counted: is(counted),
                    elsewhere,
                    beside: of.beside,
                    stands: stands(span),
                    seen: seen_on(sheet, span, [&told.zero, &told.by_line]),
                });
            }
            could.lines = lines.as_chunks::<2>().0.iter().map(|ends| on_sheet(sheet, *ends)).collect();
            if let Some((way, ends)) = drawn.or(counted).filter(|_| !own.more).map(Span::stand) {
                could.told = could.places.iter().position(|p| p.stands.is(&Stands::Length(way, ends)));
            }
        }
        let mut turned = false;
        for view in &Sheet::standard() {
            let seen = Spans::of(st, rims, size, &alike, view).with_cross_holes(rims, size, &alike, view);
            could.cut |= seen.more;
            for (span, of) in seen.spans.iter().zip(&seen.of) {
                // Holes one distance from a round part's axis are one place.
                if size.candidates.get(of.cand).is_some_and(|c| c.what == FROM_AXIS) && round_about(st, rims, of) {
                    if turned || could.places.iter().any(|p| matches!(p.stands, Stands::Length(..))) {
                        continue;
                    }
                    turned = true;
                }
                let elsewhere = sheet.is_some_and(|sheet| place::drawn_another_way(&sheet, lines, span.along));
                could.add_length(CouldBe { drawn: false, counted: false, elsewhere, beside: of.beside, stands: stands(span), seen: None });
            }
        }
    }
    if round {
        let own = rounds_of(rims, size, &alike);
        let pointed = sheet
            .as_ref()
            .filter(|_| could.told.is_none() && !alike.cut)
            .and_then(|sheet| place::rim_pointed_at(&own, sheet, lines).or_else(|| place::rim_drawn_across(&own, sheet, lines)));
        for rim in own {
            let stands = Stands::Round(rim);
            if !could.places.iter().any(|p| p.stands.is(&stands)) {
                could.places.push(CouldBe { stands, drawn: false, elsewhere: false, counted: false, beside: false, seen: None });
            }
        }
        // Neither a leader's end nor a line across tells two sizes on one axis apart.
        let on_it = |p: &CouldBe| matches!((&p.stands, pointed), (Stands::Round(r), Some(at)) if parallel(r.axis, at.axis) && place::on_line(r.center, at.center, at.axis));
        let at: Vec<usize> = (0..could.places.len()).filter(|k| could.places.get(*k).is_some_and(on_it)).collect();
        if let [k] = at[..] {
            could.told = Some(k);
            if let Some(p) = could.places.get_mut(k) {
                p.drawn = true;
            }
        }
    }
    Some(could)
}

/// Where a length is.
fn stands(span: &Span) -> Stands {
    let (way, ends) = span.stand();
    Stands::Length(way, ends)
}

impl Could {
    fn add_length(&mut self, place: CouldBe) {
        if let Some(p) = self.places.iter_mut().find(|p| p.stands.is(&place.stands)) {
            p.drawn |= place.drawn;
            p.counted |= place.counted;
            p.beside &= place.beside;
            return;
        }
        if self.places.len() >= MAX_SPANS {
            self.cut = true;
            return;
        }
        self.places.push(place);
    }
}

/// The size and place a callout stands at.
pub(super) struct Spot {
    /// Which of the row's sizes.
    pub index: usize,
    /// That size with nothing but this place's faces and centers.
    pub here: PrintCandidate,
    /// The way a length goes: one between two centers can be the same across and up.
    pub along: Option<Vec3>,
}

/// Which of a row's sizes the print's callout is for, and where, so a dimension made from it goes
/// there: a round's is where its leader ends, a length's where its dimension line does, or the one
/// counted from the print's zero. `pick` keeps to one size. None where the print doesn't tell (never
/// the nearest: a right size on the wrong place looks right), and for the sizes not told apart (a
/// chamfer, an angle, a bolt circle).
pub(super) fn stands_at(st: &ModelState, rims: &Rims, row: &PrintRow, pick: Option<usize>, corners: [[f64; 3]; 4], told: &Told) -> Option<Spot> {
    let sheet = Sheet::of(corners.map(Vec3::from))?;
    let size = row.size.as_ref()?;
    let alike = Alike::as_printed(row, pick);
    let cand = size.candidates.get(pick.unwrap_or(0))?;
    // A length's place, told by the print; none when a place meant may be one not listed.
    let length = || {
        let all = Spans::of(st, rims, size, &alike, &sheet);
        let span = told.span(&sheet, &all.spans).filter(|_| !all.more)?;
        all.spot(size, all.spans.iter().position(|s| std::ptr::eq(s, span))?)
    };
    if radius_of(cand).is_some() {
        // Taken for a round with no sign on the print, but drawn between two faces.
        if maybe_length(row, &alike)
            && let Some(spot) = length()
        {
            return Some(spot);
        }
        if alike.cut {
            return None;
        }
        let rim = place::rim_pointed_at(&rounds_of(rims, size, &alike), &sheet, &told.lines)?;
        return round_spot(st, rims, size, &alike, &rim);
    }
    if !is_linear(&cand.what) {
        return None;
    }
    length()
}

/// The faces a length is between, for lighting it: where the print says it is, the ones there, else
/// all it was measured on; for an end on a hole the hole's walls. A hole as far from the left end as
/// from the front is one size, whose faces are of both. None for a size of one thing.
pub(super) fn length_faces(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], told: &Told) -> Option<Vec<(String, usize)>> {
    let first = row.size.as_ref()?.candidates.first().filter(|c| is_linear(&c.what))?;
    let spot = stands_at(st, rims, row, None, corners, told);
    let here = spot.as_ref().map_or(first, |s| &s.here);
    let now = |f: &PrintFace| Some((f.body.clone(), super::print_places::index_now(st, f)?));
    let mut faces: Vec<(String, usize)> = here.faces.iter().filter_map(now).collect();
    for at in here.at.iter().map(|at| Vec3::from(*at)) {
        for rim in rims.rims.iter().filter(|r| place::on_line(r.circle.center, at, r.circle.axis)) {
            let round = axis_of(st, &rim.body, rim.face).is_some_and(|(origin, axis)| place::on_line(origin, at, axis));
            if round && !faces.iter().any(|(body, face)| *body == rim.body && *face == rim.face) {
                faces.push((rim.body.clone(), rim.face));
            }
        }
    }
    Some(faces)
}

/// The [`Spot`] of one of the places [`could_be`] lists for a row, told by its whole print. None for a
/// place none of its sizes was measured at, which has no faces to go on.
pub(super) fn spot_of(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], place: &Stands) -> Option<Spot> {
    let size = row.size.as_ref()?;
    let alike = Alike::fitting(row);
    match place {
        Stands::Length(..) => {
            let all = Spans::of(st, rims, size, &alike, &Sheet::of(corners.map(Vec3::from))?);
            all.spot(size, all.spans.iter().position(|s| stands(s).is(place))?)
        }
        Stands::Round(rim) => round_spot(st, rims, size, &alike, rim),
    }
}

/// The spot of the round whose axis `rim` is on.
fn round_spot(st: &ModelState, rims: &Rims, size: &PrintSize, alike: &Alike, rim: &place::Rim) -> Option<Spot> {
    let on_rim = |p: Vec3, axis: Vec3| parallel(axis, rim.axis) && place::on_line(p, rim.center, rim.axis);
    let there: Vec<place::Rim> = rounds_of(rims, size, alike).into_iter().filter(|r| on_rim(r.center, r.axis)).collect();
    // Two of the sizes on one axis: a leader's end doesn't tell them apart.
    if count_rounds(there) > 1 {
        return None;
    }
    // The size the row is matched to stays when it has that place.
    let holds = |k: &usize| rounds_of(rims, size, &Alike { sizes: vec![*k], cut: false }).iter().any(|r| on_rim(r.center, r.axis));
    let index = alike.sizes.iter().copied().find(holds)?;
    let mut here = size.candidates.get(index)?.clone();
    here.faces.retain(|f| axis_of(st, &f.body, f.index).is_some_and(|(o, a)| on_rim(o, a)));
    here.at.retain(|at| on_rim(Vec3::from(*at), rim.axis));
    Some(Spot { index, here, along: None })
}

/// Whether a row could be a length though it is matched to a round size: the print shows no
/// diameter sign, and the part has a length of that size too.
fn maybe_length(row: &PrintRow, alike: &Alike) -> bool {
    row.size.as_ref().is_some_and(|z| z.kind == "diameter" && super::print_rows::no_sign(row) && alike.of(z).any(|(_, c)| is_linear(&c.what)))
}

/// Whether a size is a length from one thing to another.
fn is_linear(what: &str) -> bool {
    LINEAR.contains(&what) || matches!(what, "edge_distance" | OUTLINE)
}

/// How many places on the part have a row's size, or one that rounds to it as printed: 1 for a size
/// at one place.
pub(super) fn places_with(st: &ModelState, rims: &Rims, row: &PrintRow, pick: Option<usize>) -> usize {
    let Some(size) = row.size.as_ref() else { return 1 };
    let Some(cand) = size.candidates.get(pick.unwrap_or(0)) else { return 1 };
    let alike = Alike::as_printed(row, pick);
    if cand.what == BOLT_CIRCLE {
        let circles = bolt_circles(size, &alike);
        let circles = if alike.cut { circles.max(2) } else { circles };
        // "2X" on one is how many holes it has, or how many circles there are. "3X" on three circles
        // of three holes is taken for the circles: the size is the same on each.
        return if u32::try_from(circles).is_ok_and(|n| n == size.count) { 1 } else { circles };
    }
    match cand.what.as_str() {
        "chamfer" => return chamfers(size, &alike),
        "angle" if !size.by_hand => return angles(rims, cand),
        _ => {}
    }
    let round = radius_of(cand).is_some();
    if !round && !is_linear(&cand.what) {
        return 1;
    }
    let count = |alike: &Alike| {
        let lengths = if !round || maybe_length(row, alike) { lengths(st, rims, size, alike) } else { 0 };
        lengths + if round { count_rounds(rounds_of(rims, size, alike)) } else { 0 }
    };
    if alike.cut {
        return count(&alike).max(more_than(size));
    }
    // "2X" says which of the sizes is meant, when the part has only that one twice.
    let said = usize::try_from(size.count).unwrap_or(0);
    let each = if said > 1 { alike.by_size(size) } else { Vec::new() };
    if each.len() > 1 && each.iter().map(&count).enumerate().all(|(k, n)| (k == 0) == (n == said)) {
        return said;
    }
    count(&alike).max(1)
}

/// How many bolt circles these are: one found round two faces of one axis has the same holes.
fn bolt_circles(size: &PrintSize, alike: &Alike) -> usize {
    let mut apart: Vec<&PrintCandidate> = Vec::new();
    for (_, c) in alike.of(size).filter(|(_, c)| c.what == BOLT_CIRCLE) {
        let shares = |o: &&PrintCandidate| o.at.iter().any(|p| c.at.iter().any(|q| place::same_point((*p).into(), (*q).into())));
        if !apart.iter().any(shares) {
            apart.push(c);
        }
    }
    apart.len().max(1)
}

/// How many chamfers have a row's size: each keeps a point, and one measured by both its legs is one.
fn chamfers(size: &PrintSize, alike: &Alike) -> usize {
    let mut apart: Vec<Vec3> = Vec::new();
    let mut cut = alike.cut;
    for (_, c) in alike.of(size).filter(|(_, c)| c.what == "chamfer") {
        cut |= c.at.len() >= MAX_CANDIDATE_PARTS;
        for p in c.at.iter().map(|p| Vec3::from(*p)) {
            if !apart.iter().any(|q| place::same_point(*q, p)) {
                apart.push(p);
            }
        }
    }
    if cut { apart.len().max(more_than(size)) } else { apart.len().max(1) }
}

/// 2 when more than one pair of the part's flat faces has an angle between them, from either side, else
/// 1, as for a cone's own angle. The pairs are of ways the faces look, so how many there are is not how
/// many places a person sees.
fn angles(rims: &Rims, cand: &PrintCandidate) -> usize {
    let ways: Vec<Vec3> = rims.flats.levels.iter().map(|l| l.dir).collect();
    let is = |a: Vec3, b: Vec3| {
        let between = solidcraft_kernel::angle_between_deg(a.into(), b.into());
        [between, 180.0 - between].iter().any(|d| (d - cand.size).abs() <= SAME_ANGLE)
    };
    let pairs: usize = ways.iter().enumerate().map(|(k, a)| ways.iter().skip(k + 1).filter(|b| is(*a, **b)).count()).sum();
    if cand.faces.len() == 2 { pairs.clamp(1, 2) } else { 1 }
}

/// How many places a row's callout speaks for when it goes on `cand`: its count, but a bolt circle's
/// is of its holes.
pub(super) fn called_out(size: &PrintSize, cand: Option<&PrintCandidate>) -> u32 {
    if cand.is_some_and(|c| c.what == BOLT_CIRCLE) { 1 } else { size.count.max(1) }
}

/// One place more than a callout says: a list cut short is always in doubt, also for a callout over
/// several places.
fn more_than(size: &PrintSize) -> usize {
    usize::try_from(size.count).map_or(2, |n| n.max(1) + 1)
}

/// How many places on the part have one of these lengths. Holes one distance from a round part's
/// axis are one place: turning the part takes one to the next.
fn lengths(st: &ModelState, rims: &Rims, size: &PrintSize, alike: &Alike) -> usize {
    let (mut turned, mut rest, mut more) = (Vec::new(), Vec::new(), false);
    // Each view sees the lengths along it; one seen by two views is one place.
    for sheet in &Sheet::standard() {
        let seen = Spans::of(st, rims, size, alike, sheet);
        more |= seen.more;
        for (span, of) in seen.spans.into_iter().zip(&seen.of) {
            let from_axis = size.candidates.get(of.cand).is_some_and(|c| c.what == FROM_AXIS);
            if from_axis && round_about(st, rims, of) { turned.push(span) } else { rest.push(span) }
        }
    }
    let count = usize::from(!turned.is_empty()) + place::count_spans_besides(&rest, &turned);
    let least = if more && !rest.is_empty() { more_than(size) } else { 1 };
    count.max(least)
}

/// Whether the part is round about the axis a hole's distance is from, out past the hole.
fn round_about(st: &ModelState, rims: &Rims, of: &SpanOf) -> bool {
    let axis = of.faces.first().and_then(|f| axis_of(st, &f.body, f.index));
    let (Some((origin, axis)), Some(at)) = (axis, of.at.first()) else { return false };
    rims.rims.iter().any(|r| place::turns_within(&r.circle, origin, axis, Vec3::from(*at)))
}

/// Whether a callout's own dimension line runs another way than every place the part has its size at:
/// the one the print means was not found.
pub(super) fn drawn_elsewhere(st: &ModelState, rims: &Rims, row: &PrintRow, pick: Option<usize>, corners: [[f64; 3]; 4], told: &Told) -> bool {
    let (Some(sheet), Some(size)) = (Sheet::of(corners.map(Vec3::from)), row.size.as_ref().filter(|z| !z.by_hand)) else { return false };
    if !size.candidates.get(pick.unwrap_or(0)).is_some_and(|c| is_linear(&c.what)) {
        return false;
    }
    let (views, alike) = (Sheet::standard(), Alike::as_printed(row, pick));
    let all: Vec<Span> = views.iter().flat_map(|view| Spans::of(st, rims, size, &alike, view).spans).collect();
    !all.is_empty() && all.iter().all(|s| place::drawn_another_way(&sheet, &told.lines, s.along))
}

/// How many places have the size of a row accepted before, when nothing kept says it was put on the
/// one the print means: the size it was accepted with names several of them.
pub(super) fn in_doubt(st: &ModelState, rims: &Rims, row: &PrintRow) -> Option<u32> {
    let size = row.size.as_ref()?;
    let mut own = row.clone();
    if let Some(z) = own.size.as_mut() {
        z.by_hand = true;
    }
    // From a round part's axis, one put on the place meant keeps that hole alone.
    let from_axis = size.candidates.first().is_some_and(|c| c.what == FROM_AXIS && c.at.len() > 1);
    if !from_axis && places_with(st, rims, &own, None) < 2 {
        return None;
    }
    u32::try_from(places_with(st, rims, row, None)).ok().filter(|n| *n > called_out(size, size.candidates.first()))
}

/// Whether the part has another size that reads as a row's does on the print, or may have.
pub(super) fn another_reads_same(row: &PrintRow) -> bool {
    let all = Alike::as_printed(row, None);
    all.cut || row.size.as_ref().is_some_and(|z| all.sizes.len() > Alike::same(z, None).sizes.len())
}

/// The way a row's linear size runs in the model, as the view its box `corners` is on shows it: by
/// the place the print's lines tell, else only when every place of that size runs the same way (the
/// nearest alone could be another one's).
pub(super) fn runs(st: &ModelState, rims: &Rims, row: &PrintRow, corners: [[f64; 3]; 4], told: &Told) -> Option<[f64; 3]> {
    let sheet = Sheet::of(corners.map(Vec3::from))?;
    let size = row.size.as_ref().filter(|z| matches!(z.status.as_str(), "matched" | "outside"))?;
    size.candidates.first().filter(|c| is_linear(&c.what))?;
    // One accepted is for the size it was accepted with.
    let alike = if row.accepted { Alike::same(size, None) } else { Alike::as_printed(row, None) };
    let all = Spans::of(st, rims, size, &alike, &sheet);
    if all.more {
        return None;
    }
    if let Some(span) = told.span(&sheet, &all.spans) {
        return Some(span.along.into());
    }
    let mut ways: Vec<Vec3> = all.spans.iter().map(|s| s.along).collect();
    for (_, c) in alike.of(size) {
        // It could be a bore's diameter, which has no way of its own.
        if !is_linear(&c.what) {
            return None;
        }
        ways_of(st, c, &sheet, &mut ways);
    }
    let first = *ways.first()?;
    ways.iter().all(|w| parallel(first, *w)).then(|| first.into())
}

/// The ways a size to a hole's center could run across the view. Unlike its places ([`Spans::of`]),
/// a hole seen from the side counts: a section gives sizes to its center.
fn ways_of(st: &ModelState, cand: &PrintCandidate, sheet: &Sheet, ways: &mut Vec<Vec3>) {
    let n = sheet.toward();
    let at = |i: usize| cand.at.iter().skip(i).map(|p| Vec3::from(*p));
    let either = |a: Vec3, b: Vec3| place::ways_along(sheet, a, b, cand.size);
    match cand.what.as_str() {
        "hole_to_face" => {
            let flats = cand.faces.iter().filter_map(|f| match solidcraft_kernel::face_surface(&st.body(&f.body)?.body, f.index)? {
                FaceSurface::Plane { normal, point } => Some((Vec3::from(normal), point)).filter(|(normal, _)| place::edge_on(*normal, n)),
                _ => None,
            });
            for (normal, point) in flats {
                ways.extend(at(0).filter_map(|p| place::to_face(p, normal, point, cand.size)));
            }
        }
        "hole_spacing" => {
            for (i, a) in at(0).enumerate() {
                ways.extend(at(i + 1).flat_map(|b| either(a, b)));
            }
        }
        "hole_from_axis" => {
            for (origin, axis) in cand.faces.iter().filter_map(|f| axis_of(st, &f.body, f.index)) {
                ways.extend(at(0).flat_map(|p| either(place::at_depth(origin, p, axis), p)));
            }
        }
        // Between flat faces or edges: every place is looked at.
        _ => {}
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
        let own = rims.rims.iter().filter(|r| p.faces.iter().any(|f| f.index == r.face && f.body == r.body)).map(|r| r.circle);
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
    let (near, far) = solidcraft_io::print_sides::sides_said(text);
    (near || !far, far || !near)
}

/// Whether a rim is one of a round size: on a face it was measured on, or round a place of it.
fn is_of(rim: &Rim, cand: &PrintCandidate, radius: f64) -> bool {
    (rim.circle.radius - radius).abs() <= SAME_MM
        && (cand.faces.iter().any(|f| f.index == rim.face && f.body == rim.body)
            || cand.at.iter().any(|at| place::on_line(rim.circle.center, Vec3::from(*at), rim.circle.axis)))
}

/// The rim of a hole at `at`, seen end on, nearest its mouth on the side looked at.
fn hole_at(rims: &Rims, cand: &PrintCandidate, at: Vec3, n: Vec3) -> Option<place::Rim> {
    let on_part = |r: &&Rim| cand.faces.is_empty() || cand.faces.iter().any(|f| f.body == r.body);
    place::outermost(rims.rims.iter().filter(on_part).map(|r| r.circle).filter(|r| place::on_line(r.center, at, n)), n)
}

/// The center of a round's own end toward `n`, where that end is open: a hole's mouth, on a step or
/// not. None for one closed there (a hole drilled from the other side).
pub(super) fn mouth(st: &Arc<ModelState>, body: &str, center: Vec3, radius: f64, n: [f64; 3]) -> Option<[f64; 3]> {
    /// How far past the end is looked, mm.
    const PAST: f64 = 0.01;
    let n = Vec3::from(n);
    let rims = Rims::of(st);
    let own = |r: &place::Rim| (r.radius - radius).abs() <= SAME_MM && place::on_line(r.center, center, n);
    let end = place::outermost(rims.rims.iter().filter(|r| r.body == body).map(|r| r.circle).filter(own), n)?.center;
    let past = st.body(body)?.body.classify_point(end + n * PAST).ok()?;
    (past == solidcraft_kernel::PointClass::Outside).then(|| end.into())
}

/// The axis of a round face: a point on it and its direction.
pub(super) fn axis_of(st: &ModelState, body: &str, face: usize) -> Option<(Vec3, Vec3)> {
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

/// What one of a row's sizes is looked for by, on a view.
struct Near<'a> {
    st: &'a ModelState,
    rims: &'a Rims,
    flats: &'a Flats,
    cand: &'a PrintCandidate,
    sheet: &'a Sheet,
}

impl Near<'_> {
    /// The directions of flat faces this view sees side on.
    fn levels(&self) -> impl Iterator<Item = &Levels> {
        let n = self.sheet.toward();
        self.flats.levels.iter().filter(move |l| place::edge_on(l.dir, n))
    }

    /// The faces of the size's bodies at a level, and where they may be measured from.
    fn level(&self, levels: &Levels, i: usize) -> Option<(End, Vec<PrintFace>)> {
        let (_, at) = levels.at.get(i)?;
        let of_size = |f: &&PrintFace| self.cand.faces.is_empty() || self.cand.faces.iter().any(|g| g.body == f.body);
        let faces: Vec<PrintFace> = at.iter().filter_map(|k| self.flats.faces.get(*k)).filter(of_size).take(MAX_AT_LEVEL).cloned().collect();
        let ends = faces.iter().filter_map(|f| face_end(self.st, &f.body, f.index, self.sheet)).collect();
        Some((End::joined(ends)?, faces))
    }

    fn flat_spans(&self, spans: &mut Spans) {
        for levels in self.levels() {
            for (i, j) in levels.apart(self.cand.size) {
                if let (Some((a, mut faces)), Some((b, others))) = (self.level(levels, i), self.level(levels, j)) {
                    faces.extend(others);
                    spans.push(Span { along: levels.dir, a, b }, faces, Vec::new());
                }
            }
        }
    }

    /// From a center to each flat level the size away.
    fn spans_from(&self, a: &End, at: [f64; 3], levels: &Levels, spans: &mut Spans) {
        for (i, along) in levels.from_point(Vec3::from(at), self.cand.size) {
            if let Some((b, faces)) = self.level(levels, i) {
                spans.push(Span { along, a: a.clone(), b }, faces, vec![at]);
            }
        }
    }

    /// The holes a size names that this view sees end on.
    fn holes(&self) -> Vec<([f64; 3], place::Rim)> {
        let n = self.sheet.toward();
        self.cand.at.iter().filter_map(|at| Some((*at, hole_at(self.rims, self.cand, Vec3::from(*at), n)?))).collect()
    }

    /// The holes a size names that this view sees from the side, each with its axis: a section gives
    /// sizes to their center lines.
    fn side_on(&self) -> Vec<([f64; 3], Vec3)> {
        let n = self.sheet.toward();
        let axis = |at: &[f64; 3]| {
            let of = |r: &&Rim| place::edge_on(r.circle.axis, n) && place::on_line(r.circle.center, Vec3::from(*at), r.circle.axis);
            Some((*at, self.rims.rims.iter().find(of)?.circle.axis))
        };
        self.cand.at.iter().filter_map(axis).collect()
    }

    fn to_flats(&self, spans: &mut Spans) {
        for (at, hole) in self.holes() {
            for levels in self.levels() {
                self.spans_from(&End::of_hole(hole, self.sheet), at, levels, spans);
            }
        }
        for (at, axis) in self.side_on() {
            for levels in self.levels().filter(|l| place::edge_on(l.dir, axis)) {
                self.spans_from(&End::of_axis(Vec3::from(at)), at, levels, spans);
            }
        }
    }

    /// Between edges and round ends: two points a place.
    fn outline_spans(&self, spans: &mut Spans) {
        for [p, q] in self.cand.at.as_chunks::<2>().0 {
            let (a, b) = (Vec3::from(*p), Vec3::from(*q));
            for along in place::ways_along(self.sheet, a, b, self.cand.size) {
                if let (Some(a), Some(b)) = (End::of_face(vec![a], self.sheet), End::of_face(vec![b], self.sheet)) {
                    spans.push(Span { along, a, b }, Vec::new(), vec![*p, *q]);
                }
            }
        }
    }

    /// Between two holes, or from a round part's axis to one.
    fn hole_spans(&self, spans: &mut Spans) {
        let holes = self.holes();
        let ways = |a: Vec3, b: Vec3| place::ways_along(self.sheet, a, b, self.cand.size);
        if self.cand.what == "hole_spacing" {
            for (i, (at, a)) in holes.iter().enumerate() {
                for (to, b) in &holes[i + 1..] {
                    for along in ways(a.center, b.center) {
                        let (a, b) = (End::of_hole(*a, self.sheet), End::of_hole(*b, self.sheet));
                        spans.push(Span { along, a, b }, Vec::new(), vec![*at, *to]);
                    }
                }
            }
            let side_on = self.side_on();
            for (i, (at, axis)) in side_on.iter().enumerate() {
                for (to, _) in side_on.iter().skip(i + 1).filter(|(_, other)| parallel(*axis, *other)) {
                    let (a, b) = (Vec3::from(*at), Vec3::from(*to));
                    for along in ways(a, b).into_iter().filter(|w| place::edge_on(*w, *axis)) {
                        spans.push(Span { along, a: End::of_axis(a), b: End::of_axis(b) }, Vec::new(), vec![*at, *to]);
                    }
                }
            }
            return;
        }
        let n = self.sheet.toward();
        for f in &self.cand.faces {
            let Some((origin, axis)) = axis_of(self.st, &f.body, f.index).filter(|(_, a)| parallel(*a, n)) else { continue };
            for (at, hole) in &holes {
                let axis_at = place::at_depth(origin, hole.center, axis);
                for along in ways(axis_at, hole.center) {
                    spans.push(Span { along, a: End::of_axis(axis_at), b: End::of_hole(*hole, self.sheet) }, vec![f.clone()], vec![*at]);
                }
            }
        }
    }

    /// From a round edge where no flat face is, to a flat level or another such edge.
    fn edge_spans(&self, spans: &mut Spans) {
        let edge = |at: &[f64; 3]| {
            let here = |r: &&Rim| place::same_point(r.circle.center, Vec3::from(*at));
            Some((*at, self.rims.rims.iter().find(here)?.circle.axis))
        };
        let edges: Vec<([f64; 3], Vec3)> = self.cand.at.iter().filter_map(edge).collect();
        for (i, (at, axis)) in edges.iter().enumerate() {
            let a = End::of_axis(Vec3::from(*at));
            for levels in self.levels().filter(|l| parallel(l.dir, *axis)) {
                self.spans_from(&a, *at, levels, spans);
            }
            for (to, _) in edges.iter().skip(i + 1).filter(|(_, other)| parallel(*axis, *other)) {
                for along in place::ways_along(self.sheet, Vec3::from(*at), Vec3::from(*to), self.cand.size) {
                    if parallel(along, *axis) {
                        spans.push(Span { along, a: a.clone(), b: End::of_axis(Vec3::from(*to)) }, Vec::new(), vec![*at, *to]);
                    }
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
        assert_eq!(sides_of("\u{00D8}.250 NEAR & FAR SIDE"), (true, true));
        assert_eq!(sides_of("Ø.500 THRU"), (true, true));
    }
}
