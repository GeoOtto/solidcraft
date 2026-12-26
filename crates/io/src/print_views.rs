//! The views of the part on a print's page: which side of the model each one shows, where it sits
//! on the sheet and at what scale, found by laying the model's own outline (its exact visible lines
//! from each of the six sides, [`ModelView`]) over the page's line work ([`PageLines`]).
//!
//! - **Scale.** The scales the sheet names, 1:1, and the ratios most of the long lines and circles
//!   agree on are tried; the whole sheet is taken at the one whose views explain the most line work.
//!   A view at a scale of its own is found when that scale is written by it. A view that is not an
//!   outside view of the part (a section, a detail, a 3D picture) stays on the sheet, and
//!   [`Looked::left`] says so.
//! - **In line.** A drawing lines its views up, so once one view is found, the four places beside,
//!   above and below it can each hold only one side of the part, at the same scale: a view is taken
//!   there on a lower share of its lines, as long as its outline is drawn ([`beside`]).
//! - **Which side.** Several sides of a plain part look alike. Of the sides that fit a place equally
//!   well, the set that fits together as a third-angle (else a first-angle) drawing is taken.
//! - **What belongs to a view.** The lines and text joined to its outline or near it (its dimensions
//!   and callouts), nearest view first; the border, the title block and the notes are left.
//!
//! Nothing here changes the model or a tolerance: the answer places a picture for a person to look
//! at. Lengths are millimetres on the sheet or the model as named.

use crate::print_lines::PageLines;
use crate::print_read::{TextSpan, sheet_length};

#[path = "print_sections.rs"]
pub mod sections;

/// A side of the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Front,
    Back,
    Top,
    Bottom,
    Right,
    Left,
}

impl Side {
    /// Every side, the ones a drawing shows most first.
    pub const ALL: [Side; 6] = [Side::Front, Side::Top, Side::Right, Side::Left, Side::Back, Side::Bottom];

    /// The model directions to the right and up on the view, as signed axes (`3` is +z, `-1` is -x).
    /// The model is z up with its front looking along +y, as the app's view cube has it.
    #[must_use]
    pub fn axes(self) -> [i8; 2] {
        match self {
            Side::Front => [1, 3],
            Side::Back => [-1, 3],
            Side::Top => [1, 2],
            Side::Bottom => [1, -2],
            Side::Right => [2, 3],
            Side::Left => [-2, 3],
        }
    }

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Side::Front => "Front",
            Side::Back => "Back",
            Side::Top => "Top",
            Side::Bottom => "Bottom",
            Side::Right => "Right",
            Side::Left => "Left",
        }
    }
}

/// The signed axis square to two others, right-handed: the way out of the page to the reader.
#[must_use]
pub fn toward_reader([right, up]: [i8; 2]) -> i8 {
    let third = 6 - right.abs() - up.abs();
    let turns = matches!((right.abs(), up.abs()), (1, 2) | (2, 3) | (3, 1));
    let sign = right.signum() * up.signum() * if turns { 1 } else { -1 };
    third * sign
}

/// The model's visible lines from one side: millimetres in the view's own plane (x right, y up).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelView {
    pub side: Side,
    pub lines: Vec<[[f64; 2]; 2]>,
    /// Curved pieces, as points along them.
    pub curves: Vec<Vec<[f64; 2]>>,
    /// The circles and arcs seen square on: centre and radius.
    pub circles: Vec<([f64; 2], f64)>,
}

/// A view found on the sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundView {
    pub side: Side,
    /// The model directions the sheet's right and up show, as signed axes: the side's own, turned
    /// with the view when it is drawn turned on the sheet.
    pub axes: [i8; 2],
    /// Sheet millimetres to a model millimetre: 0.5 for a 1:2 view.
    pub scale: f64,
    /// Where the model's origin falls on the sheet.
    pub origin: [f64; 2],
    /// The part's outline on the sheet: `[x0, y0, x1, y1]`.
    pub outline: [f64; 4],
    /// The outline with the dimensions and callouts that belong to the view.
    pub area: [f64; 4],
    /// The share of the part's visible lines from this side that the print draws here, 0 to 1.
    pub fit: f64,
    /// The other sides that fit this place as well, when no other view in line with it settles
    /// which one it is (a plate of through holes drawn in one view).
    pub also: Vec<Side>,
    /// The page's lines, curves and text spans that belong to the view.
    pub owned: Owned,
}

/// What a page's search for views came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looked {
    pub views: Vec<FoundView>,
    /// What stays on the sheet, and why.
    pub left: Vec<Left>,
}

/// Something drawn on the sheet that is not laid on the part.
#[derive(Clone, Debug, PartialEq)]
pub enum Left {
    /// A view the sheet names (`SECTION A-A`, `DETAIL B`, `VIEW C-C`): its title.
    Named(String),
    /// A drawing no side of the part fits well enough: its box on the sheet, and the side that
    /// comes nearest with its fit.
    Unlike { area: [f64; 4], nearest: Option<(Side, f64)> },
    /// A 3D picture, by the way its lines run ([`is_picture`]): its box on the sheet.
    Picture { area: [f64; 4] },
}

/// Indices into the page's lines and curves, and the text spans given with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Owned {
    pub lines: Vec<usize>,
    pub curves: Vec<usize>,
    pub spans: Vec<usize>,
}

/// A print line may be this far off the model's, millimetres on the sheet.
const NEAR_MM: f64 = 0.4;
/// The size of a cell of the page's line map, millimetres.
const CELL_MM: f64 = 0.25;
/// How far apart the model's lines are tested, millimetres on the sheet.
const STEP_MM: f64 = 0.5;
/// Most points one view is tested at.
const MAX_TESTS: usize = 6_000;
/// The least share of a view's visible lines the print must draw.
const LEAST_FIT: f64 = 0.7;
/// The same at a scale only guessed from the lengths, where a plain box fits much that is not it.
const LEAST_GUESSED_FIT: f64 = 0.85;
/// The least of its lines a view drawn in line with another must have, and the least of its outline:
/// the place and the scale are known, and prints leave out edges the model has.
const LEAST_IN_LINE_FIT: f64 = 0.4;
const LEAST_IN_LINE_EDGE: f64 = 0.6;
/// The least fit of a first view that others in line bear out.
const LEAST_BORNE_OUT_FIT: f64 = 0.5;
/// Places tried for a view in line with another.
const IN_LINE_PLACES: usize = 6;
/// How far from a view its own scale may be written, millimetres.
const SCALE_REACH_MM: f64 = 45.0;
/// A drawing left on the sheet is named from this size up, millimetres each way.
const LEAST_LEFT_MM: f64 = 20.0;
/// A group of lines this near the sheet's edge is its border or title block.
const EDGE_MM: f64 = 22.0;
/// The lines of words a frame of notes has at least, and the share of it they fill.
const LEAST_NOTE_LINES: usize = 4;
const LEAST_WRITTEN: f64 = 0.15;
/// How far off its box's sides a note's frame may run, millimetres: a rounded corner.
const FRAME_MM: f64 = 4.0;
/// The least a view may measure on the sheet, millimetres of outline drawn.
const LEAST_DRAWN_MM: f64 = 20.0;
/// Fits this close are one fit: the sides look alike there.
const ALIKE: f64 = 0.04;
/// Lines shorter than this on the sheet are not matched end to end (text strokes, arrowheads).
const LEAST_LINE_MM: f64 = 2.5;
/// Most of the longest lines, and most circles, matched end to end: the page's, and a view's.
const MAX_PAGE_LINES: usize = 1_500;
const MAX_VIEW_LINES: usize = 120;
const MAX_PAGE_CIRCLES: usize = 500;
const MAX_VIEW_CIRCLES: usize = 60;
/// Scales tried besides the ones the sheet names.
const VOTED_SCALES: usize = 5;
/// Places tried for each side, turn and scale.
const PLACES: usize = 4;
/// A dimension's line further than this from a view's outline is not the view's, nor a text that
/// starts further off, millimetres.
const REACH_MM: f64 = 60.0;
/// Lines this close on the sheet are joined, millimetres.
const JOINED_MM: f64 = 2.0;
/// The most an extension line stops short of the part it measures, whole millimetres.
const GAP_MM: u32 = 5;
/// A line this share of the sheet's side is the border.
const BORDER_SHARE: f64 = 0.8;
/// Largest sheet mapped, millimetres a side (an E-size roll print is 1.2 m by 3 m).
const MAX_SHEET_MM: f64 = 4_000.0;

/// The views of the part on `page`, and what stays on the sheet. The scales the sheet names are
/// read from `spans` ([`stated_scales`]).
#[must_use]
pub fn look_for_views(page: &PageLines, spans: &[TextSpan], models: &[ModelView]) -> Looked {
    let sides = [page.width_mm, page.height_mm];
    if !sides.iter().all(|v| (1.0..=MAX_SHEET_MM).contains(v)) {
        return Looked::default();
    }
    let stated = stated_scales(spans);
    let map = LineMap::of(page);
    let long = Long::of(&page.lines, &page.circles, LEAST_LINE_MM, MAX_PAGE_LINES, MAX_PAGE_CIRCLES);
    let turned: Vec<Turned> = models.iter().flat_map(|m| (0..4).map(move |quarter| Turned::of(m, quarter))).collect();
    let sections: Vec<[f64; 2]> = view_titles(spans).into_iter().filter(|t| t.text.starts_with("SECTION")).map(|t| t.at).collect();
    let sheet = SheetLines { long: &long, map: &map, views: &turned, sections: &sections };
    let mut scales: Vec<(f64, f64)> = Vec::new();
    let named = stated.iter().copied().chain([1.0]).map(|s| (s, LEAST_FIT));
    for (s, least) in named.chain(voted_scales(&long, &turned).into_iter().map(|s| (s, LEAST_GUESSED_FIT))) {
        if (1e-3..=1e3).contains(&s) && !scales.iter().any(|(t, _)| (t / s - 1.0).abs() < 2e-3) {
            scales.push((s, least));
        }
    }
    let mut best: Option<(f64, Vec<Slot>)> = None;
    for (scale, least) in &scales {
        let slots = slots_at(*scale, *least, &sheet);
        let explained: f64 = slots.iter().filter_map(|s| s.fits.first()).map(|p| p.fit * p.drawn_mm).sum();
        if explained > 0.0 && best.as_ref().is_none_or(|(b, _)| explained > b * 1.02) {
            best = Some((explained, slots));
        }
    }
    let (slots, mut chosen) = match best {
        Some((_, slots)) => {
            let chosen = in_line(&settle(&slots), &sheet);
            (slots, chosen)
        }
        None => (Vec::new(), borne_out(&scales, &sheet)),
    };
    at_own_scale(&mut chosen, spans, &sheet);
    let mut views: Vec<FoundView> = chosen
        .iter()
        .filter_map(|p| {
            let t = turned.get(p.view)?;
            Some(FoundView {
                side: t.side,
                axes: t.axes,
                scale: p.scale,
                origin: p.origin,
                outline: p.outline,
                area: p.outline,
                fit: p.fit,
                also: also(&slots, &chosen, p),
                owned: Owned::default(),
            })
        })
        .collect();
    let groups = share_out(page, spans, &mut views);
    let left = left_on_sheet(&groups, page, spans, &views, &scales, &sheet);
    Looked { views, left }
}

/// The page's lines as the search reads them, and the model's sides it looks for.
struct SheetLines<'a> {
    long: &'a Long,
    map: &'a LineMap,
    views: &'a [Turned],
    /// Where the titles of its sections stand: what is drawn over one is no outside view, though a
    /// section's outline can be the outline of one.
    sections: &'a [[f64; 2]],
}

impl SheetLines<'_> {
    fn is_section(&self, b: [f64; 4]) -> bool {
        self.sections.iter().any(|t| t[0] >= b[0] && t[0] <= b[2] && (0.0..=SCALE_REACH_MM).contains(&(b[1] - t[1])))
    }
}

/// The model directions a drawing shows beside a view showing `[r, u]`: along the row (`axis` 0) or
/// the column (1), on the right or above (`after`) or on the other side.
fn neighbour([r, u]: [i8; 2], axis: usize, after: bool, third_angle: bool) -> [i8; 2] {
    let n = toward_reader([r, u]);
    let toward = if after == third_angle { 1 } else { -1 };
    if axis == 0 { [-n * toward, u] } else { [r, -n * toward] }
}

/// `chosen` with every view drawn in line with one of them, taking the way of laying a drawing out
/// (third-angle or first) that explains more.
fn in_line(chosen: &[Laid], sheet: &SheetLines) -> Vec<Laid> {
    let grown = |third_angle: bool| {
        // From the best view and those in line with another; a weaker one off on its own may be a
        // chance fit over the lines of a view still to be found, so it is only added where none is.
        let best = chosen.iter().map(|l| l.fit).fold(0.0, f64::max);
        let seed = |l: &Laid| l.fit >= best || chosen.iter().any(|o| follows(l, o, third_angle) || follows(o, l, third_angle));
        let (mut all, others): (Vec<Laid>, Vec<Laid>) = chosen.iter().cloned().partition(seed);
        let mut others = others.into_iter();
        let mut from = 0;
        loop {
            let Some(anchor) = all.get(from).cloned() else {
                let free = |l: &Laid| all.iter().all(|t| t.side != l.side && overlap_share(t.outline, l.outline) < 0.02);
                let Some(next) = others.by_ref().find(free) else { break };
                all.push(next);
                continue;
            };
            for (axis, after) in [(0, true), (0, false), (1, true), (1, false)] {
                all.extend(beside(&anchor, axis, after, third_angle, &all, sheet));
            }
            from += 1;
        }
        // The layout the views found on their own already keep counts as much as a view.
        let kept = chosen.iter().flat_map(|a| chosen.iter().map(move |b| (a, b))).filter(|(a, b)| follows(a, b, third_angle)).count();
        let worth = all.iter().map(|l| l.fit).sum::<f64>() + kept as f64;
        (worth, all)
    };
    let (third, first) = (grown(true), grown(false));
    if first.0 > third.0 + 0.05 { first.1 } else { third.1 }
}

/// The view a drawing puts beside `anchor` that way, when it is drawn there.
fn beside(anchor: &Laid, axis: usize, after: bool, third_angle: bool, taken: &[Laid], sheet: &SheetLines) -> Option<Laid> {
    let wanted = neighbour(anchor.axes, axis, after, third_angle);
    let (index, view) = sheet.views.iter().enumerate().find(|(_, v)| v.axes == wanted)?;
    if taken.iter().any(|t| t.side == view.side) {
        return None;
    }
    let clear = |l: &Laid| {
        let beyond = if after { l.outline[axis] > anchor.outline[axis + 2] } else { l.outline[axis + 2] < anchor.outline[axis] };
        beyond && !sheet.is_section(l.outline) && taken.iter().all(|t| overlap_share(t.outline, l.outline) < 0.02)
    };
    places_in_line(view, anchor.scale, sheet.long, axis, anchor.origin[1 - axis])
        .into_iter()
        .filter_map(|origin| lay(index, view, anchor.scale, origin, sheet.map, LEAST_IN_LINE_FIT))
        .filter(|l| l.edge_fit >= LEAST_IN_LINE_EDGE && clear(l))
        .max_by(|a, b| (a.fit + a.edge_fit).total_cmp(&(b.fit + b.edge_fit)))
}

/// The views of a sheet none of which fits well enough alone: a first one that others in line with
/// it bear out.
fn borne_out(scales: &[(f64, f64)], sheet: &SheetLines) -> Vec<Laid> {
    let mut best: Option<(f64, Vec<Laid>)> = None;
    for (scale, _) in scales.iter().filter(|(_, least)| *least < LEAST_GUESSED_FIT) {
        let slots = slots_at(*scale, LEAST_BORNE_OUT_FIT, sheet);
        for first in slots.iter().flat_map(|s| &s.fits).filter(|l| l.edge_fit >= LEAST_IN_LINE_EDGE).take(24) {
            let all = in_line(std::slice::from_ref(first), sheet);
            let worth: f64 = all.iter().map(|l| l.fit).sum();
            if all.len() > 1 && best.as_ref().is_none_or(|(b, _)| worth > *b) {
                best = Some((worth, all));
            }
        }
    }
    best.map(|(_, all)| all).unwrap_or_default()
}

/// Add the views drawn at a scale of their own, written by them.
fn at_own_scale(chosen: &mut Vec<Laid>, spans: &[TextSpan], sheet: &SheetLines) {
    let Some(main) = chosen.first().map(|c| c.scale) else { return };
    for span in spans {
        for scale in stated_scales(std::slice::from_ref(span)) {
            if (scale / main - 1.0).abs() < 2e-3 {
                continue;
            }
            let p = middle([span.corners[0], span.corners[2]]);
            let by = |b: [f64; 4]| p[0] >= b[0] - 5.0 && p[0] <= b[2] + 5.0 && p[1] >= b[1] - SCALE_REACH_MM && p[1] <= b[3] + SCALE_REACH_MM;
            let slot = slots_at(scale, LEAST_FIT, sheet).into_iter().filter_map(|s| s.fits.into_iter().next());
            let free = |l: &Laid| by(l.outline) && chosen.iter().all(|c| overlap_share(c.outline, l.outline) < 0.02);
            if let Some(l) = slot.into_iter().find(free) {
                chosen.push(l);
            }
        }
    }
}

/// What is drawn on the sheet and laid on no side: the views it names, and the drawings no side
/// fits.
fn left_on_sheet(
    groups: &[[f64; 4]],
    page: &PageLines,
    spans: &[TextSpan],
    views: &[FoundView],
    scales: &[(f64, f64)],
    sheet: &SheetLines,
) -> Vec<Left> {
    let mut left: Vec<Left> = Vec::new();
    let mut titled: Vec<[f64; 2]> = Vec::new();
    for title in view_titles(spans) {
        if !left.iter().any(|l| matches!(l, Left::Named(t) if *t == title.text)) {
            left.push(Left::Named(title.text));
        }
        titled.push(title.at);
    }
    let apart = |b: &[f64; 4]| views.iter().all(|v| overlap_share(v.outline, *b) < 0.2);
    let big = |b: &[f64; 4]| b[2] - b[0] >= LEAST_LEFT_MM && b[3] - b[1] >= LEAST_LEFT_MM;
    // A title stands under its view, or over it.
    let has_title = |b: &[f64; 4]| {
        titled.iter().any(|t| t[0] >= b[0] - 10.0 && t[0] <= b[2] + 10.0 && t[1] >= b[1] - SCALE_REACH_MM && t[1] <= b[3] + SCALE_REACH_MM)
    };
    let main = views.first().map(|v| v.scale);
    let (pictures, loose): (Vec<[f64; 4]>, Vec<[f64; 4]>) = groups
        .iter()
        .copied()
        .filter(|b| big(b) && apart(b) && !has_title(b) && !is_written(spans, b) && !is_boxed_note(page, spans, b))
        .take(12)
        .partition(|b| is_picture(page, b));
    left.extend(pictures.into_iter().map(|area| Left::Picture { area }));
    if loose.is_empty() {
        return left;
    }
    let mut near: Vec<Laid> = Vec::new();
    for (scale, _) in scales.iter().filter(|(s, _)| main.is_none_or(|m| (s / m - 1.0).abs() < 2e-3)) {
        near.extend(slots_at(*scale, 0.2, sheet).into_iter().flat_map(|s| s.fits));
    }
    for area in loose {
        let here = near.iter().filter(|l| overlap_share(l.outline, area) > 0.5);
        let nearest = here.max_by(|a, b| a.fit.total_cmp(&b.fit)).map(|l| (l.side, l.fit));
        left.push(Left::Unlike { area, nearest });
    }
    left
}

/// Whether the frame `area` holds writing, a notes box or a table, and not a drawing: a view's sizes
/// are a few numbers apart, a frame of notes is lines of words that fill it.
fn is_written(spans: &[TextSpan], area: &[f64; 4]) -> bool {
    let (mut lines, mut filled) = (0, 0.0);
    for s in spans.iter().filter(|s| within(area, middle([s.corners[0], s.corners[2]]))) {
        let b = s.corners.iter().fold(EMPTY, |b, p| with_point(b, *p));
        filled += (b[2] - b[0]) * (b[3] - b[1]);
        lines += usize::from(has_word(s));
    }
    lines >= LEAST_NOTE_LINES && filled >= LEAST_WRITTEN * (area[2] - area[0]) * (area[3] - area[1])
}

/// Whether `area` is a box, square-cornered or rounded, with nothing drawn in it and words in it:
/// a note, however short. A size alone in a box is no word, so a plain block's view is kept.
fn is_boxed_note(page: &PageLines, spans: &[TextSpan], area: &[f64; 4]) -> bool {
    let on_frame = |p: &[f64; 2]| {
        let [left, bottom, right, top] = *area;
        [p[0] - left, right - p[0], p[1] - bottom, top - p[1]].into_iter().any(|d| d <= FRAME_MM)
    };
    let mut runs = page.lines.iter().map(|l| l.as_slice()).chain(page.curves.iter().map(Vec::as_slice));
    spans.iter().any(|s| has_word(s) && within(area, middle([s.corners[0], s.corners[2]])))
        && runs.all(|run| {
            let b = run.iter().fold(EMPTY, |b, p| with_point(b, *p));
            let center = middle([[b[0], b[1]], [b[2], b[3]]]);
            // A side's middle is on the frame too; a line across the box has only its ends there.
            !within(area, center) || (on_frame(&center) && run.iter().all(on_frame))
        })
}

/// Whether what is drawn in `area` is a 3D picture: most of its line work leans, along two ways that
/// lean apart and are not square to each other, and next to none of it is level. The outside views,
/// sections and details of a part run mostly level and upright, and a view turned on the sheet keeps
/// its lines square.
fn is_picture(page: &PageLines, area: &[f64; 4]) -> bool {
    /// The least an axis of the part leans, and the least two are off square, as a sine and cosine.
    const LEAN: f64 = 0.12;
    /// The least share of the line work that leans, and that each way has.
    const LEANING: f64 = 0.4;
    const EACH: f64 = 0.12;
    /// The most of it that is level: a six-sided part's view leans two ways as well.
    const LEVEL: f64 = 0.15;
    let long: Vec<(f64, [f64; 2])> = page
        .lines
        .iter()
        .filter(|l| within(area, middle(**l)))
        .map(|l| (sheet_length(minus(l[1], l[0])), minus(l[1], l[0])))
        .filter(|(length, _)| *length >= LEAST_LINE_MM)
        // Pointing right, so a line and its reverse are one.
        .map(|(length, d)| (length, [d[0].abs() / length, if d[0] < 0.0 { -d[1] } else { d[1] } / length]))
        .collect();
    let all: f64 = long.iter().map(|(length, _)| length).sum();
    let leaning = |d: &[f64; 2]| d[0] > LEAN && d[1].abs() > LEAN;
    // The way most of the leaning lines run, up to the right or down to it.
    let main_way = |up: bool| {
        let ways = || long.iter().filter(move |(_, d)| leaning(d) && (d[1] > 0.0) == up);
        ways()
            .take(MAX_VIEW_LINES)
            .map(|(_, way)| (ways().filter(|(_, d)| same_way(*way, *d)).map(|(length, _)| length).sum::<f64>(), *way))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let (Some((up, a)), Some((down, b))) = (main_way(true), main_way(false)) else { return false };
    let lean: f64 = long.iter().filter(|(_, d)| leaning(d)).map(|(length, _)| length).sum();
    let level: f64 = long.iter().filter(|(_, d)| d[1].abs() <= LEAN).map(|(length, _)| length).sum();
    lean >= LEANING * all && level <= LEVEL * all && up.min(down) >= EACH * all && (a[0] * b[0] + a[1] * b[1]).abs() > LEAN
}

fn within(area: &[f64; 4], p: [f64; 2]) -> bool {
    p[0] >= area[0] && p[0] <= area[2] && p[1] >= area[1] && p[1] <= area[3]
}

/// Whether a text holds a word of three letters or more.
fn has_word(s: &TextSpan) -> bool {
    s.text.split(|c: char| !c.is_alphabetic()).any(|w| w.chars().count() >= 3)
}

/// The title of a view that is not an outside view of the part.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewTitle {
    /// As the sheet has it, in capitals: `SECTION A-A`.
    pub text: String,
    pub at: [f64; 2],
}

/// The titles of the sections, details and arrow views the sheet names.
#[must_use]
pub fn view_titles(spans: &[TextSpan]) -> Vec<ViewTitle> {
    let mut out = Vec::new();
    for span in spans {
        let words: Vec<String> =
            span.text.to_uppercase().replace(['\u{2013}', '\u{2014}', '\u{2212}'], "-").split_whitespace().map(str::to_owned).collect();
        let (kind, letters) = match words.split_first() {
            Some((kind, rest)) if matches!(kind.as_str(), "SECTION" | "DETAIL" | "VIEW") => (kind.as_str(), rest),
            // An ISO drawing heads a section with its letters alone.
            Some(_) if words.len() <= 3 && words.concat().contains('-') => ("SECTION", words.as_slice()),
            _ => continue,
        };
        // `A-A`, `A - A` or `B`; a sentence that starts with the word is a note.
        let letters: String =
            letters.iter().take_while(|w| w.len() <= 5 && w.chars().all(|c| c.is_ascii_uppercase() || c == '-')).map(String::as_str).collect();
        let fits = match letters.split('-').collect::<Vec<_>>().as_slice() {
            [one] => (1..=2).contains(&one.len()) && kind != "VIEW",
            [a, b] => (1..=2).contains(&a.len()) && a == b,
            _ => false,
        };
        if fits && out.len() < 64 {
            out.push(ViewTitle { text: format!("{kind} {letters}"), at: middle([span.corners[0], span.corners[2]]) });
        }
    }
    out
}

/// The scales written on a sheet (`SCALE 1:2`, `SCALE: 2/1`, a bare `1:2`), as sheet to model.
#[must_use]
pub fn stated_scales(spans: &[TextSpan]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for span in spans {
        let text = span.text.to_ascii_uppercase();
        let after = text.split("SCALE").nth(1);
        for word in after.unwrap_or(&text).split_whitespace() {
            let word = word.trim_matches(|c: char| !c.is_ascii_digit());
            let pair = word.split_once(':').or_else(|| after.and_then(|_| word.split_once('/')));
            let Some((a, b)) = pair else { continue };
            let (Ok(a), Ok(b)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) else { continue };
            let s = a / b;
            if s.is_finite() && (0.01..=100.0).contains(&s) && !out.contains(&s) && out.len() < 16 {
                out.push(s);
            }
        }
    }
    out
}

fn minus(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn middle([a, b]: [[f64; 2]; 2]) -> [f64; 2] {
    [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
}

/// The longest lines and biggest circles, with each line's length and unit direction (pointing
/// right, or up when upright, so a line and its reverse are one).
struct Long {
    lines: Vec<([[f64; 2]; 2], f64, [f64; 2])>,
    circles: Vec<([f64; 2], f64)>,
}

impl Long {
    fn of(lines: &[[[f64; 2]; 2]], circles: &[([f64; 2], f64)], least: f64, most: usize, most_circles: usize) -> Long {
        let mut kept: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                let d = minus(l[1], l[0]);
                let length = sheet_length(d);
                (length >= least && length.is_finite()).then(|| {
                    let sign = if d[0] < -1e-6 * length || (d[0].abs() <= 1e-6 * length && d[1] < 0.0) { -1.0 } else { 1.0 };
                    (*l, length, [sign * d[0] / length, sign * d[1] / length])
                })
            })
            .collect();
        kept.sort_by(|a, b| b.1.total_cmp(&a.1));
        kept.truncate(most);
        let mut circles = circles.to_vec();
        circles.sort_by(|a, b| b.1.total_cmp(&a.1));
        circles.truncate(most_circles);
        Long { lines: kept, circles }
    }
}

/// A model view turned by quarter turns on the sheet.
struct Turned {
    side: Side,
    axes: [i8; 2],
    long: Long,
    /// Every visible piece, for the test against the page.
    pieces: Vec<Vec<[f64; 2]>>,
    /// Its box, model millimetres on the turned view.
    bounds: [f64; 4],
}

impl Turned {
    fn of(m: &ModelView, quarter: usize) -> Turned {
        let turn = |p: [f64; 2]| match quarter {
            1 => [-p[1], p[0]],
            2 => [-p[0], -p[1]],
            3 => [p[1], -p[0]],
            _ => p,
        };
        let [r, u] = m.side.axes();
        // What the sheet's right and up show once the view is turned counter-clockwise.
        let axes = match quarter {
            1 => [-u, r],
            2 => [-r, -u],
            3 => [u, -r],
            _ => [r, u],
        };
        let lines: Vec<[[f64; 2]; 2]> = m.lines.iter().map(|l| l.map(turn)).collect();
        let circles: Vec<([f64; 2], f64)> = m.circles.iter().map(|(c, r)| (turn(*c), *r)).collect();
        let curves = m.curves.iter().map(|c| c.iter().map(|p| turn(*p)).collect::<Vec<_>>());
        let pieces: Vec<Vec<[f64; 2]>> = lines.iter().map(|l| l.to_vec()).chain(curves).collect();
        let bounds = pieces.iter().flatten().fold(EMPTY, |b, p| with_point(b, *p));
        Turned { side: m.side, axes, long: Long::of(&lines, &circles, 1e-6, MAX_VIEW_LINES, MAX_VIEW_CIRCLES), pieces, bounds }
    }
}

const EMPTY: [f64; 4] = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];

fn with_point(b: [f64; 4], p: [f64; 2]) -> [f64; 4] {
    [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]
}

fn same_way(a: [f64; 2], b: [f64; 2]) -> bool {
    a[0] * b[0] + a[1] * b[1] > 0.9999
}

/// The page-to-model ratios most line lengths and circle radii agree on.
fn voted_scales(page: &Long, views: &[Turned]) -> Vec<f64> {
    use cad_geom::det::DetMath;
    // Half-percent steps of the ratio's logarithm.
    const STEP: f64 = 0.005;
    let mut votes: std::collections::BTreeMap<i64, (f64, f64)> = std::collections::BTreeMap::new();
    let mut vote = |ratio: f64, weight: f64| {
        if (1e-3..=1e3).contains(&ratio) {
            let bin = (ratio.det_ln() / STEP).round() as i64;
            let slot = votes.entry(bin).or_insert((0.0, 0.0));
            slot.0 += weight;
            slot.1 += weight * ratio;
        }
    };
    for view in views {
        for (_, model, way) in &view.long.lines {
            for (_, length, along) in page.lines.iter().take(400) {
                if same_way(*way, *along) {
                    vote(length / model, 1.0);
                }
            }
        }
        for (_, model) in &view.long.circles {
            for (_, radius) in page.circles.iter().take(200) {
                vote(radius / model, 2.0);
            }
        }
    }
    let mut votes: Vec<(f64, f64)> = votes.into_values().collect();
    votes.sort_by(|a, b| b.0.total_cmp(&a.0));
    votes.iter().take(VOTED_SCALES).map(|(weight, sum)| plain(sum / weight)).collect()
}

/// A ratio within a third of a percent of a drawing scale (`n:1`, `1:n`, `3:2`) is that scale.
fn plain(ratio: f64) -> f64 {
    for a in 1..=20 {
        for b in 1..=20 {
            let s = f64::from(a) / f64::from(b);
            if (a == 1 || b == 1 || b == 2 || a == 2) && (ratio / s - 1.0).abs() < 3e-3 {
                return s;
            }
        }
    }
    ratio
}

/// Which way the page's lines run through each small square of the sheet, a bit a direction.
struct LineMap {
    across: usize,
    up: usize,
    cells: Vec<u8>,
}

impl LineMap {
    fn of(page: &PageLines) -> LineMap {
        let (across, up) = ((page.width_mm / CELL_MM) as usize + 1, (page.height_mm / CELL_MM) as usize + 1);
        let mut map = LineMap { across, up, cells: vec![0; across.saturating_mul(up)] };
        for [a, b] in &page.lines {
            map.stamp(*a, *b);
        }
        for w in page.curves.iter().flat_map(|c| c.windows(2)) {
            if let [a, b] = w {
                map.stamp(*a, *b);
            }
        }
        map
    }

    fn cell(&self, p: [f64; 2]) -> Option<(usize, usize)> {
        let (x, y) = (p[0] / CELL_MM, p[1] / CELL_MM);
        (x >= 0.0 && y >= 0.0 && x < self.across as f64 && y < self.up as f64).then_some((x as usize, y as usize))
    }

    fn stamp(&mut self, a: [f64; 2], b: [f64; 2]) {
        let d = minus(b, a);
        let length = sheet_length(d);
        let Some(bits) = way_bits(d) else { return };
        let steps = ((length / CELL_MM).ceil() as usize).clamp(1, 40_000);
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            if let Some((x, y)) = self.cell([a[0] + d[0] * t, a[1] + d[1] * t])
                && let Some(cell) = self.cells.get_mut(y * self.across + x)
            {
                *cell |= bits;
            }
        }
    }

    /// Whether a line running along `bits` passes within [`NEAR_MM`] of `p`.
    fn drawn(&self, p: [f64; 2], bits: u8) -> bool {
        const REACH: usize = (NEAR_MM / CELL_MM) as usize;
        let Some((x, y)) = self.cell(p) else { return false };
        let rows = y.saturating_sub(REACH)..=(y + REACH).min(self.up - 1);
        rows.into_iter().any(|row| {
            let (from, to) = (x.saturating_sub(REACH), (x + REACH).min(self.across - 1));
            self.cells.get(row * self.across + from..=row * self.across + to).is_some_and(|c| c.iter().any(|v| v & bits != 0))
        })
    }
}

/// The eighth-of-a-half-turn directions a run along `d` counts as: its own and the nearer
/// neighbour, so two lines a few degrees apart always share one.
fn way_bits(d: [f64; 2]) -> Option<u8> {
    let length = sheet_length(d);
    if !(length > 1e-9) {
        return None;
    }
    let turn = cad_geom::det::atan2(d[1], d[0]).rem_euclid(std::f64::consts::PI) / std::f64::consts::PI * 8.0;
    let own = turn.floor();
    let other = if turn - own < 0.5 { own + 7.0 } else { own + 1.0 };
    Some(1 << (own as u32 % 8) | 1 << (other as u32 % 8))
}

/// A turned view (by index) laid on the sheet, and how well the print draws it there.
#[derive(Clone, Debug)]
struct Laid {
    view: usize,
    side: Side,
    axes: [i8; 2],
    scale: f64,
    origin: [f64; 2],
    outline: [f64; 4],
    fit: f64,
    /// The same of the lines along its outline's box alone; 1 when it has none (a round part).
    edge_fit: f64,
    drawn_mm: f64,
}

/// A place on the sheet holding a view, and the sides that fit it about equally, best first.
struct Slot {
    fits: Vec<Laid>,
}

fn slots_at(scale: f64, least: f64, sheet: &SheetLines) -> Vec<Slot> {
    let mut laid: Vec<Laid> = Vec::new();
    for (index, view) in sheet.views.iter().enumerate() {
        let here = places(view, scale, sheet.long);
        laid.extend(here.into_iter().filter_map(|origin| lay(index, view, scale, origin, sheet.map, least)).filter(|l| !sheet.is_section(l.outline)));
    }
    // The most line work explained first; a fit alone would put a plain box before the real view.
    laid.sort_by(|a, b| (b.fit * b.drawn_mm).total_cmp(&(a.fit * a.drawn_mm)));
    let mut slots: Vec<Slot> = Vec::new();
    for l in laid {
        let mut hit = false;
        for slot in &mut slots {
            let Some(first) = slot.fits.first() else { continue };
            if overlap_share(first.outline, l.outline) > 0.2 {
                hit = true;
                let same = first.outline.iter().zip(&l.outline).all(|(a, b)| (a - b).abs() < 2.0);
                if same && l.fit >= first.fit - ALIKE && !slot.fits.iter().any(|f| f.view == l.view) {
                    slot.fits.push(l.clone());
                }
                break;
            }
        }
        if !hit && slots.len() < 24 {
            slots.push(Slot { fits: vec![l] });
        }
    }
    slots
}

/// The part of the smaller box that two boxes share.
fn overlap_share(a: [f64; 4], b: [f64; 4]) -> f64 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = |r: [f64; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    w * h / area(a).min(area(b)).max(1e-9)
}

/// Votes for where the model's origin falls on the sheet.
#[derive(Default)]
struct Places(std::collections::BTreeMap<(i64, i64), (f64, [f64; 2])>);

impl Places {
    fn vote(&mut self, o: [f64; 2], weight: f64) {
        // Half-millimetre squares, counted twice (the second grid shifted half a square), so a true
        // place never splits its votes over an edge.
        for (grid, shift) in [(0, 0.0), (1, 0.5)] {
            let key = |v: f64| 2 * ((v / 0.5 + shift).floor() as i64) + grid;
            let slot = self.0.entry((key(o[0]), key(o[1]))).or_insert((0.0, [0.0, 0.0]));
            slot.0 += weight;
            slot.1 = [slot.1[0] + weight * o[0], slot.1[1] + weight * o[1]];
        }
    }

    /// The places with the most votes, no two on one another.
    fn most(self, count: usize) -> Vec<[f64; 2]> {
        let mut votes: Vec<(f64, [f64; 2])> = self.0.into_values().collect();
        votes.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<[f64; 2]> = Vec::new();
        for (weight, sum) in votes {
            let o = [sum[0] / weight, sum[1] / weight];
            if out.iter().all(|p| sheet_length(minus(*p, o)) > 0.5) {
                out.push(o);
                if out.len() >= count {
                    break;
                }
            }
        }
        out
    }
}

/// Where the model's origin may fall on the sheet: where the most of the view's lines and circles
/// land on a line or circle of their own size.
fn places(view: &Turned, scale: f64, page: &Long) -> Vec<[f64; 2]> {
    let mut votes = Places::default();
    let origin = |sheet: [f64; 2], model: [f64; 2]| [sheet[0] - scale * model[0], sheet[1] - scale * model[1]];
    for (line, length, way) in &view.long.lines {
        let wanted = length * scale;
        if wanted < LEAST_LINE_MM {
            continue;
        }
        // The page's lines are longest first.
        let from = page.lines.partition_point(|l| l.1 > wanted + NEAR_MM);
        for (seen, _, along) in page.lines[from..].iter().take_while(|l| l.1 >= wanted - NEAR_MM) {
            if same_way(*way, *along) {
                votes.vote(origin(middle(*seen), middle(*line)), wanted);
            }
        }
    }
    for (center, radius) in &view.long.circles {
        let wanted = radius * scale;
        for (seen, r) in &page.circles {
            if (r - wanted).abs() <= NEAR_MM / 2.0 {
                votes.vote(origin(*seen, *center), 4.0 * wanted);
            }
        }
    }
    votes.most(PLACES)
}

/// The same with the origin known across the row or column (`at`, on the axis other than `free`): a
/// line only partly drawn, or run on into another, still counts for as much as lies on it.
fn places_in_line(view: &Turned, scale: f64, page: &Long, free: usize, at: f64) -> Vec<[f64; 2]> {
    let known = 1 - free;
    let mut votes = Places::default();
    let mut vote = |o: f64, weight: f64| votes.vote(if free == 0 { [o, at] } else { [at, o] }, weight);
    for (line, length, way) in view.long.lines.iter().filter(|l| l.1 * scale >= LEAST_LINE_MM) {
        let on = |p: [f64; 2]| [scale * p[0] + if known == 0 { at } else { 0.0 }, scale * p[1] + if known == 1 { at } else { 0.0 }];
        let [a, b] = line.map(on);
        for (seen, l, _) in page.lines.iter().filter(|l| same_way(*way, l.2)) {
            if way[known].abs() < 0.05 {
                // Along the row: end to end.
                if (l - length * scale).abs() <= NEAR_MM && (seen[0][known] - a[known]).abs() <= NEAR_MM {
                    vote(middle(*seen)[free] - middle([a, b])[free], *l);
                }
                continue;
            }
            let span = |p: [[f64; 2]; 2]| [p[0][known].min(p[1][known]), p[0][known].max(p[1][known])];
            let (m, s) = (span([a, b]), span(*seen));
            let shared = m[1].min(s[1]) - m[0].max(s[0]);
            if shared >= LEAST_LINE_MM.min(m[1] - m[0]) && shared >= 0.5 * (m[1] - m[0]) {
                // Both at the shared part's middle.
                let mid = f64::midpoint(m[1].min(s[1]), m[0].max(s[0]));
                let across = |p: [f64; 2]| p[free] + (mid - p[known]) * way[free] / way[known];
                vote(across(seen[0]) - across(a), shared);
            }
        }
    }
    for (center, radius) in &view.long.circles {
        let (c, wanted) = (center[known] * scale + at, radius * scale);
        for (seen, r) in &page.circles {
            if (r - wanted).abs() <= NEAR_MM / 2.0 && (seen[known] - c).abs() <= NEAR_MM {
                vote(seen[free] - scale * center[free], 4.0 * wanted);
            }
        }
    }
    votes.most(IN_LINE_PLACES)
}

fn lay(index: usize, view: &Turned, scale: f64, origin: [f64; 2], map: &LineMap, least: f64) -> Option<Laid> {
    let on = |p: [f64; 2]| [origin[0] + scale * p[0], origin[1] + scale * p[1]];
    let total: f64 = view.pieces.iter().flat_map(|p| p.windows(2)).map(|w| scale * sheet_length(minus(w[1], w[0]))).sum();
    if !(total.is_finite() && total >= LEAST_DRAWN_MM) {
        return None;
    }
    let step = STEP_MM.max(total / MAX_TESTS as f64);
    let (mut tests, mut hits) = (0usize, 0usize);
    let (mut edge_tests, mut edge_hits) = (0usize, 0usize);
    let [x0, y0, x1, y1] = view.bounds;
    let (lo, hi) = (on([x0, y0]), on([x1, y1]));
    let on_edge = |p: [f64; 2]| (0..2).any(|k| (p[k] - lo[k]).abs() < NEAR_MM || (p[k] - hi[k]).abs() < NEAR_MM);
    let mut carried = step / 2.0;
    for piece in &view.pieces {
        for w in piece.windows(2) {
            let [a, b] = [on(w[0]), on(w[1])];
            let d = minus(b, a);
            let length = sheet_length(d);
            let Some(bits) = way_bits(d) else { continue };
            while carried < length {
                let t = carried / length;
                let p = [a[0] + d[0] * t, a[1] + d[1] * t];
                let drawn = usize::from(map.drawn(p, bits));
                tests += 1;
                hits += drawn;
                if on_edge(p) {
                    edge_tests += 1;
                    edge_hits += drawn;
                }
                carried += step;
            }
            carried -= length;
        }
    }
    let fit = hits as f64 / tests.max(1) as f64;
    (fit >= least).then_some(Laid {
        view: index,
        side: view.side,
        axes: view.axes,
        scale,
        origin,
        outline: [lo[0], lo[1], hi[0], hi[1]],
        fit,
        edge_fit: if edge_tests < 10 { 1.0 } else { edge_hits as f64 / edge_tests as f64 },
        drawn_mm: total,
    })
}

/// One side for each place, no side twice: the set that fits together as a drawing.
fn settle(slots: &[Slot]) -> Vec<Laid> {
    /// How much fitting the drawing's layout counts, against a fit from 0 to 1.
    const LAYOUT: f64 = 0.3;
    let rank = |s: Side| Side::ALL.iter().position(|a| *a == s).unwrap_or(0) as f64 * 1e-3;
    let mut best: Option<(f64, Vec<Laid>)> = None;
    for (at, slot) in slots.iter().enumerate() {
        for anchor in &slot.fits {
            for third_angle in [true, false] {
                // A drawing is third-angle unless first-angle fits better.
                let mut total = anchor.fit - rank(anchor.side) + if third_angle { 0.01 } else { 0.0 };
                // An anchor drawn upright, before one lying on its side.
                total += if anchor.axes == anchor.side.axes() { 0.02 } else { 0.0 };
                let mut chosen = vec![anchor.clone()];
                for (_, other) in slots.iter().enumerate().filter(|(k, _)| *k != at) {
                    let worth = |l: &Laid| l.fit - rank(l.side) + if follows(anchor, l, third_angle) { LAYOUT } else { 0.0 };
                    let pick = other.fits.iter().filter(|l| chosen.iter().all(|c| c.side != l.side)).max_by(|a, b| worth(a).total_cmp(&worth(b)));
                    if let Some(l) = pick {
                        total += worth(l);
                        chosen.push(l.clone());
                    }
                }
                if best.as_ref().is_none_or(|(b, _)| total > b + 1e-9) {
                    best = Some((total, chosen));
                }
            }
        }
    }
    best.map(|(_, chosen)| chosen).unwrap_or_default()
}

/// The other sides that fit `one`'s place as well, unless a view in line with it settles its side.
fn also(slots: &[Slot], chosen: &[Laid], one: &Laid) -> Vec<Side> {
    let settles = |c: &Laid| [true, false].into_iter().any(|third| follows(c, one, third) || follows(one, c, third));
    if chosen.iter().any(|c| c.side != one.side && settles(c)) {
        return Vec::new();
    }
    let here = |s: &&Slot| s.fits.iter().any(|f| f.view == one.view && f.origin == one.origin);
    // A side whose fewer lines all lie on this one's leaves some of the drawing unexplained: not it.
    let alike = |f: &Laid| f.drawn_mm >= one.drawn_mm * (1.0 - ALIKE);
    let fits = |side: Side| slots.iter().find(here).is_some_and(|s| s.fits.iter().any(|f| f.side == side && alike(f)));
    Side::ALL.into_iter().filter(|s| chosen.iter().all(|c| c.side != *s) && fits(*s)).collect()
}

/// Whether `other` shows the side, turned the way, that a drawing puts there beside `anchor`.
fn follows(anchor: &Laid, other: &Laid, third_angle: bool) -> bool {
    let center = |b: [f64; 4]| middle([[b[0], b[1]], [b[2], b[3]]]);
    let d = minus(center(other.outline), center(anchor.outline));
    // In line with the anchor: its projection along the row or column.
    let in_line = |a: usize| (anchor.outline[a] - other.outline[a]).abs() < 1.0 && (anchor.outline[a + 2] - other.outline[a + 2]).abs() < 1.0;
    let axis = if in_line(1) {
        0
    } else if in_line(0) {
        1
    } else {
        return false;
    };
    other.axes == neighbour(anchor.axes, axis, d[axis] > 0.0, third_angle)
}

/// Give each view the lines, curves and text that belong to it, and grow its area round them. The
/// boxes of the drawings that belong to none, off the sheet's edges, biggest first.
fn share_out(page: &PageLines, spans: &[TextSpan], views: &mut [FoundView]) -> Vec<[f64; 4]> {
    let border = |l: &[[f64; 2]; 2]| {
        let d = minus(l[1], l[0]);
        d[0].abs() > BORDER_SHARE * page.width_mm || d[1].abs() > BORDER_SHARE * page.height_mm
    };
    let mut joined = Joined::of(page.width_mm, page.height_mm);
    for l in page.lines.iter().filter(|l| !border(l)) {
        joined.stamp(l[0], l[1]);
    }
    for w in page.curves.iter().flat_map(|c| c.windows(2)) {
        joined.stamp(w[0], w[1]);
    }
    for s in spans {
        for k in 0..4 {
            joined.stamp(s.corners[k], s.corners[(k + 1) % 4]);
        }
        joined.stamp(s.corners[0], s.corners[2]);
    }
    joined.join();
    // What touches the outline, or starts a dimension's gap outside it.
    let groups: Vec<std::collections::BTreeSet<u32>> = views.iter().map(|v| joined.near(v.outline)).collect();
    let outlines: Vec<[f64; 4]> = views.iter().map(|v| v.outline).collect();
    // The view an item belongs to: of those it is joined to, the one its middle is nearest. A line
    // is in reach with both its ends; a text by its near one, as a long one runs on from there.
    let owner = |points: &[[f64; 2]], joins: &std::collections::BTreeSet<u32>, is_text: bool| -> Option<usize> {
        let bounds = points.iter().fold(EMPTY, |b, p| with_point(b, *p));
        let center = middle([[bounds[0], bounds[1]], [bounds[2], bounds[3]]]);
        let away = |b: &[f64; 4], p: [f64; 2]| sheet_length([(b[0] - p[0]).max(p[0] - b[2]).max(0.0), (b[1] - p[1]).max(p[1] - b[3]).max(0.0)]);
        outlines
            .iter()
            .enumerate()
            .filter(|(k, b)| {
                let inside = away(b, center) == 0.0;
                let of_group = groups.get(*k).is_some_and(|s| !s.is_disjoint(joins));
                let in_reach = |p: &[f64; 2]| away(b, *p) <= REACH_MM;
                (inside || of_group) && if is_text { points.iter().any(in_reach) } else { points.iter().all(in_reach) }
            })
            .map(|(k, b)| (k, away(b, center)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    };
    let mut give = |points: &[[f64; 2]], joins: &std::collections::BTreeSet<u32>, put: fn(&mut Owned) -> &mut Vec<usize>, index: usize, is_text| {
        if let Some(v) = owner(points, joins, is_text).and_then(|k| views.get_mut(k)) {
            put(&mut v.owned).push(index);
            v.area = points.iter().fold(v.area, |b, p| with_point(b, *p));
        }
    };
    for (i, l) in page.lines.iter().enumerate().filter(|(_, l)| !border(l)) {
        give(l, &joined.of_first(l), |o| &mut o.lines, i, false);
    }
    for (i, c) in page.curves.iter().enumerate() {
        give(c, &joined.of_first(c), |o| &mut o.curves, i, false);
    }
    for (i, s) in spans.iter().enumerate() {
        // A size often stands a little off the dimension line it reads.
        give(&s.corners, &joined.near(s.corners.iter().fold(EMPTY, |b, p| with_point(b, *p))), |o| &mut o.spans, i, true);
    }
    let ours: std::collections::BTreeSet<u32> = groups.into_iter().flatten().collect();
    let mut boxes: std::collections::BTreeMap<u32, [f64; 4]> = std::collections::BTreeMap::new();
    let runs = page.lines.iter().filter(|l| !border(l)).map(|l| l.as_slice()).chain(page.curves.iter().map(Vec::as_slice));
    for run in runs {
        for g in joined.of_first(run).difference(&ours) {
            let b = boxes.entry(*g).or_insert(EMPTY);
            *b = run.iter().fold(*b, |b, p| with_point(b, *p));
        }
    }
    let inside = |b: &[f64; 4]| b[0] > EDGE_MM && b[1] > EDGE_MM && b[2] < page.width_mm - EDGE_MM && b[3] < page.height_mm - EDGE_MM;
    let mut boxes: Vec<[f64; 4]> = boxes.into_values().filter(inside).collect();
    let area = |b: &[f64; 4]| (b[2] - b[0]) * (b[3] - b[1]);
    boxes.sort_by(|a, b| area(b).total_cmp(&area(a)));
    boxes
}

/// Which of the sheet's line work hangs together, on a millimetre grid.
struct Joined {
    across: usize,
    up: usize,
    /// 0 for blank, else the group.
    cells: Vec<u32>,
}

impl Joined {
    const REACH: usize = (JOINED_MM / 2.0) as usize;

    fn of(width: f64, height: f64) -> Joined {
        let (across, up) = (width as usize + 2, height as usize + 2);
        Joined { across, up, cells: vec![0; across * up] }
    }

    fn at(&self, p: [f64; 2]) -> Option<usize> {
        (p[0] >= 0.0 && p[1] >= 0.0 && p[0] < self.across as f64 && p[1] < self.up as f64).then(|| p[1] as usize * self.across + p[0] as usize)
    }

    fn stamp(&mut self, a: [f64; 2], b: [f64; 2]) {
        let d = minus(b, a);
        let steps = ((sheet_length(d) * 2.0).ceil() as usize).clamp(1, 20_000);
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            let p = [a[0] + d[0] * t, a[1] + d[1] * t];
            let Some(i) = self.at(p) else { continue };
            let (x, y) = (i % self.across, i / self.across);
            for row in y.saturating_sub(Self::REACH)..=(y + Self::REACH).min(self.up - 1) {
                let (from, to) = (x.saturating_sub(Self::REACH), (x + Self::REACH).min(self.across - 1));
                if let Some(cells) = self.cells.get_mut(row * self.across + from..=row * self.across + to) {
                    cells.fill(u32::MAX);
                }
            }
        }
    }

    /// Number the groups.
    fn join(&mut self) {
        let mut next = 1;
        let mut stack = Vec::new();
        for start in 0..self.cells.len() {
            if self.cells[start] != u32::MAX {
                continue;
            }
            self.cells[start] = next;
            stack.push(start);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % self.across, i / self.across);
                let near = [
                    (x > 0).then(|| i - 1),
                    (x + 1 < self.across).then_some(i + 1),
                    (y > 0).then(|| i - self.across),
                    (y + 1 < self.up).then_some(i + self.across),
                ];
                for n in near.into_iter().flatten() {
                    if self.cells[n] == u32::MAX {
                        self.cells[n] = next;
                        stack.push(n);
                    }
                }
            }
            next += 1;
        }
    }

    /// The groups on a box's edges or up to [`GAP_MM`] outside them.
    fn near(&self, [x0, y0, x1, y1]: [f64; 4]) -> std::collections::BTreeSet<u32> {
        let mut found = std::collections::BTreeSet::new();
        for g in (0..=GAP_MM).map(f64::from) {
            let c = [[x0 - g, y0 - g], [x1 + g, y0 - g], [x1 + g, y1 + g], [x0 - g, y1 + g]];
            // A point a millimetre, so no extension line slips between two.
            let steps = (x1 - x0).max(y1 - y0).clamp(1.0, MAX_SHEET_MM) as u32 + 2 * GAP_MM + 1;
            for (a, b) in c.iter().zip(c.iter().cycle().skip(1)) {
                for t in (0..=steps).map(|i| f64::from(i) / f64::from(steps)) {
                    found.extend(self.group([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]));
                }
            }
        }
        found
    }

    /// The group a run of line work starts in.
    fn of_first(&self, points: &[[f64; 2]]) -> std::collections::BTreeSet<u32> {
        points.first().and_then(|p| self.group(*p)).into_iter().collect()
    }

    fn group(&self, p: [f64; 2]) -> Option<u32> {
        self.at(p).and_then(|i| self.cells.get(i).copied()).filter(|g| *g != 0)
    }
}

#[cfg(test)]
#[path = "print_views_tests.rs"]
mod tests;
