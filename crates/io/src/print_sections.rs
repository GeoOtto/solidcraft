//! Sections on a print's page: the cutting line a section is named by, drawn across one of the
//! views found ([`cutting_lines`]), and where the section itself is drawn ([`place_section`]), so
//! the model can be cut where the print cuts it and the print's section laid on the cut.
//!
//! The section's letters stand at both ends of its line. Where exactly the line runs, and which way
//! its arrows look, are read from the line work by the letters; several lines may run there (a bore's
//! center line, a dimension's), so all of them are given, likeliest first, and the caller cuts the
//! model at each and takes the one the print's section fits.

use super::{
    EDGE_MM, FoundView, LEAST_LINE_MM, Laid, LineMap, Long, MAX_PAGE_CIRCLES, MAX_PAGE_LINES, ModelView, Owned, PageLines, SCALE_REACH_MM,
    SheetLines, TextSpan, Turned, middle, minus, overlap_share, sheet_length, slots_at, stated_scales, view_titles,
};

/// How far to the side of its cutting line a section's letter may stand, millimetres.
const LETTER_REACH_MM: f64 = 25.0;
/// How far from the letters the line may end, millimetres.
const END_GAP_MM: f64 = 15.0;
/// Two letters of one line are this well in line, millimetres.
const LETTERS_IN_LINE_MM: f64 = 6.0;
/// The least of its view's width the letters stand apart.
const LEAST_APART: f64 = 0.5;
/// Pieces of a chain line lie this close to one line, millimetres.
const ONE_LINE_MM: f64 = 0.3;
/// Most lines tried for one section.
const MAX_CUTS: usize = 5;
/// The least of its visible lines a section must have drawn: it stands by its title, and hatching
/// or a rib left uncut puts much of a real one off.
const LEAST_SECTION_FIT: f64 = 0.5;
const LEAST_SECTION_EDGE: f64 = 0.6;

/// A straight section named on the sheet, whose cutting line crosses a view found.
#[derive(Clone, Debug, PartialEq)]
pub struct CuttingLine {
    /// The section's title: `SECTION B-B`.
    pub title: String,
    /// Where the title stands on the sheet.
    pub titled: [f64; 2],
    /// The view the line is drawn on.
    pub view: usize,
    /// The model axis the cut is square to: 1, 2 or 3.
    pub axis: i8,
    /// Where along that axis it may cut, model millimetres, likeliest first.
    pub levels: Vec<f64>,
    /// How far off the sheet's drawing may put a level, model millimetres.
    pub give: f64,
    /// Which way along the axis its arrows look (1 or -1), when they were read.
    pub looks: Option<i8>,
}

/// The straight cutting lines of the sections the sheet names. A stepped one is found as the
/// straight lines at its ends.
#[must_use]
pub fn cutting_lines(page: &PageLines, spans: &[TextSpan], views: &[FoundView]) -> Vec<CuttingLine> {
    let mut out: Vec<CuttingLine> = Vec::new();
    for title in view_titles(spans) {
        let Some(letter) = title.text.strip_prefix("SECTION ").and_then(|l| l.split('-').next()) else { continue };
        if out.iter().any(|c| c.title == title.text) {
            continue;
        }
        let at: Vec<[f64; 2]> = spans.iter().filter(|s| s.text.trim() == letter).map(|s| middle([s.corners[0], s.corners[2]])).take(24).collect();
        let mut best: Option<(f64, CuttingLine)> = None;
        for (index, view) in views.iter().enumerate() {
            for (k, a) in at.iter().enumerate() {
                for b in &at[k + 1..] {
                    // Along an upright line (1) or a level one (0).
                    for along in [0, 1] {
                        let Some(off) = ends_off(view, *a, *b, along) else { continue };
                        if best.as_ref().is_some_and(|(o, _)| *o <= off) {
                            continue;
                        }
                        let (from, to) = if a[along] < b[along] { (*a, *b) } else { (*b, *a) };
                        let across = 1 - along;
                        let axis = view.axes[across];
                        let level = |sheet: f64| (sheet - view.origin[across]) / view.scale * f64::from(axis.signum());
                        let found = lines_at(page, view, from, to, along);
                        let looks = found.first().and_then(|at| arrows(page, *at, from, to, along)).map(|way| way * axis.signum());
                        best = Some((
                            off,
                            CuttingLine {
                                title: title.text.clone(),
                                titled: title.at,
                                view: index,
                                axis: axis.abs(),
                                levels: found.into_iter().map(level).collect(),
                                give: ONE_LINE_MM / view.scale,
                                looks,
                            },
                        ));
                    }
                }
            }
        }
        out.extend(best.map(|(_, c)| c).filter(|c| !c.levels.is_empty()));
    }
    out
}

/// How far from the ends of `view` two letters stand, when they can be a cutting line's across it.
fn ends_off(view: &FoundView, a: [f64; 2], b: [f64; 2], along: usize) -> Option<f64> {
    let across = 1 - along;
    let (lo, hi) = (view.outline[along], view.outline[along + 2]);
    let (from, to) = (a[along].min(b[along]), a[along].max(b[along]));
    let side = f64::midpoint(a[across], b[across]);
    let in_line = (a[across] - b[across]).abs() <= LETTERS_IN_LINE_MM;
    let on_view = side >= view.outline[across] - LETTER_REACH_MM && side <= view.outline[across + 2] + LETTER_REACH_MM;
    let apart = to - from >= LEAST_APART * (hi - lo);
    let off = (from - lo).abs() + (to - hi).abs();
    (in_line && on_view && apart && off <= 0.5 * (hi - lo) + 4.0 * LETTER_REACH_MM).then_some(off)
}

/// Where the lines by both letters run, on the sheet, the ones that end nearest the letters first.
fn lines_at(page: &PageLines, view: &FoundView, from: [f64; 2], to: [f64; 2], along: usize) -> Vec<f64> {
    let across = 1 - along;
    let letters = f64::midpoint(from[across], to[across]);
    // Each line's place, and how near its pieces come to either letter.
    let mut runs: Vec<(f64, f64, f64)> = Vec::new();
    for [a, b] in &page.lines {
        let at = f64::midpoint(a[across], b[across]);
        let straight = (a[across] - b[across]).abs() < 0.05 && (a[along] - b[along]).abs() >= 1.0;
        if !straight || (at - letters).abs() > LETTER_REACH_MM || at <= view.outline[across] || at >= view.outline[across + 2] {
            continue;
        }
        let (lo, hi) = (a[along].min(b[along]), a[along].max(b[along]));
        let gap = |p: f64| (lo - p).max(p - hi).max(0.0);
        let (g, h) = (gap(from[along]), gap(to[along]));
        match runs.iter_mut().find(|r| (r.0 - at).abs() <= ONE_LINE_MM) {
            Some(r) => (r.1, r.2) = (r.1.min(g), r.2.min(h)),
            None => runs.push((at, g, h)),
        }
    }
    runs.retain(|r| r.1 <= END_GAP_MM && r.2 <= END_GAP_MM);
    // A line with arrows at both ends is the cutting line; then the nearest.
    let arrowed = |r: &(f64, f64, f64)| arrows(page, r.0, from, to, along).is_some();
    runs.sort_by(|a, b| {
        arrowed(b).cmp(&arrowed(a)).then((a.1 + a.2).total_cmp(&(b.1 + b.2))).then((a.0 - letters).abs().total_cmp(&(b.0 - letters).abs()))
    });
    runs.into_iter().map(|r| r.0).take(MAX_CUTS).collect()
}

/// Which way (1 right or up, -1 the other) the arrows at both ends of the line at `at` point.
fn arrows(page: &PageLines, at: f64, from: [f64; 2], to: [f64; 2], along: usize) -> Option<i8> {
    let across = 1 - along;
    let way = |letter: [f64; 2]| {
        let mut found: Option<(f64, i8)> = None;
        for [a, b] in &page.lines {
            let length = (a[across] - b[across]).abs();
            let by = (a[along] - letter[along]).abs();
            if (a[along] - b[along]).abs() > 0.05 || !(3.0..=LETTER_REACH_MM).contains(&length) || by > END_GAP_MM {
                continue;
            }
            // From the line out to one side.
            let end = if (a[across] - at).abs() < 0.6 {
                b
            } else if (b[across] - at).abs() < 0.6 {
                a
            } else {
                continue;
            };
            if found.is_none_or(|(d, _)| by < d) {
                found = Some((by, if end[across] > at { 1 } else { -1 }));
            }
        }
        found.map(|f| f.1)
    };
    let (a, b) = (way(from)?, way(to)?);
    (a == b).then_some(a)
}

/// Where the section titled at `titled` is drawn, as the best fitting of `cuts` (the cut model's
/// visible lines, each with how much it is favored), and which of them it is.
#[must_use]
pub fn place_section(
    page: &PageLines,
    spans: &[TextSpan],
    titled: [f64; 2],
    cuts: &[(ModelView, f64)],
    views: &[FoundView],
) -> Option<(usize, FoundView)> {
    let map = LineMap::of(page);
    let long = Long::of(&page.lines, &page.circles, LEAST_LINE_MM, MAX_PAGE_LINES, MAX_PAGE_CIRCLES);
    // Its own scale, written by its title, then the views', then what else the sheet names.
    let near = |s: &&TextSpan| sheet_length(minus(middle([s.corners[0], s.corners[2]]), titled)) <= SCALE_REACH_MM;
    let own: Vec<TextSpan> = spans.iter().filter(near).cloned().collect();
    let mut scales: Vec<f64> = Vec::new();
    for s in stated_scales(&own).into_iter().chain(views.iter().map(|v| v.scale)).chain(stated_scales(spans)).chain([1.0]) {
        if !scales.iter().any(|t| (t / s - 1.0).abs() < 2e-3) {
            scales.push(s);
        }
    }
    let by_title = |b: [f64; 4]| {
        titled[0] >= b[0] - 10.0 && titled[0] <= b[2] + 10.0 && titled[1] >= b[1] - SCALE_REACH_MM && titled[1] <= b[3] + SCALE_REACH_MM
    };
    let on_sheet = |b: [f64; 4]| b[0] > EDGE_MM / 2.0 && b[1] > EDGE_MM / 2.0 && b[2] < page.width_mm && b[3] < page.height_mm;
    let mut best: Option<(f64, usize, Laid)> = None;
    for scale in scales.into_iter().take(6) {
        for (index, (model, favor)) in cuts.iter().enumerate() {
            let turned: Vec<Turned> = (0..4).map(|quarter| Turned::of(model, quarter)).collect();
            let sheet = SheetLines { long: &long, map: &map, views: &turned, sections: &[] };
            for l in slots_at(scale, LEAST_SECTION_FIT, &sheet).into_iter().flat_map(|s| s.fits) {
                let free = views.iter().all(|v| overlap_share(v.outline, l.outline) < 0.05);
                let worth = l.fit + favor;
                if l.edge_fit >= LEAST_SECTION_EDGE
                    && free
                    && by_title(l.outline)
                    && on_sheet(l.outline)
                    && best.as_ref().is_none_or(|(b, _, _)| worth > b + 1e-6)
                {
                    best = Some((worth, index, l));
                }
            }
        }
        // A scale the print means explains it; no need to guess on.
        if best.as_ref().is_some_and(|(_, _, l)| l.fit > 0.8) {
            break;
        }
    }
    best.map(|(_, index, l)| {
        let found = FoundView {
            side: l.side,
            axes: l.axes,
            scale: l.scale,
            origin: l.origin,
            outline: l.outline,
            area: l.outline,
            fit: l.fit,
            also: Vec::new(),
            owned: Owned::default(),
        };
        (index, found)
    })
}

/// Share the sheet's lines and text out again, with the sections among the views.
pub fn share_again(page: &PageLines, spans: &[TextSpan], views: &mut [FoundView]) {
    for v in views.iter_mut() {
        (v.area, v.owned) = (v.outline, Owned::default());
    }
    super::share_out(page, spans, views);
}
