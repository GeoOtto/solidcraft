//! One view cut out of a print's page, to be laid over the model ([`crate::print_views`] finds
//! it): the page's picture round the view and its dimensions, with the paper clear, the ink light
//! with a dark edge (read over a light part and over a dark window alike), and what belongs to
//! another view or to the sheet left out. Display only, as [`crate::print_render`]'s picture is.

use crate::print_lines::PageLines;
use crate::print_read::{TextSpan, sheet_length};
use crate::print_render::PagePicture;
use crate::print_views::{FoundView, Owned};
use crate::{IoError, Result};

/// Sheet left round a view's own ink, millimetres.
const MARGIN_MM: f64 = 1.0;
/// How far a line's ink reaches to each side of it, millimetres.
const INK_MM: f64 = 0.45;
/// The dark edge round the ink, pixels.
const EDGE_PX: usize = 2;
/// The ink's colour, and its edge's (the app draws the model's own annotations to match).
pub const INK: [u8; 3] = [255, 240, 178];
pub const EDGE: [u8; 3] = [16, 20, 26];
/// How solid the edge is.
pub const EDGE_ALPHA: f32 = 0.85;
/// Fainter ink than this is paper.
const LEAST_INK: f32 = 0.06;

/// A view's picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    /// PNG, with an alpha channel.
    pub png: Vec<u8>,
    pub pixels: [u32; 2],
    /// The part of the sheet it shows, millimetres: `[x0, y0, x1, y1]`, y up.
    pub rect: [f64; 4],
}

/// Cut view `index` of `views` out of `picture`, the picture of `page`.
pub fn cut_view(picture: &PagePicture, page: &PageLines, spans: &[TextSpan], views: &[FoundView], index: usize) -> Result<Cut> {
    let view = views.get(index).ok_or_else(|| IoError::Invalid("no such view".to_owned()))?;
    let across = f64::from(picture.width) / page.width_mm;
    let (wide, high) = (picture.width as usize, picture.height as usize);
    if !(across.is_finite() && across > 0.0) || picture.rgba.len() != wide.saturating_mul(high).saturating_mul(4) {
        return Err(IoError::Invalid("the print's picture is not one of this page".to_owned()));
    }
    // Whole pixels of the picture, from its top left.
    let px = |v: f64, most: usize| (v * across).clamp(0.0, most as f64) as usize;
    let [x0, y0, x1, y1] = view.area;
    let left = px(x0 - MARGIN_MM, wide);
    let right = (px(x1 + MARGIN_MM, wide) + 1).min(wide);
    let top = px(page.height_mm - y1 - MARGIN_MM, high);
    let bottom = (px(page.height_mm - y0 + MARGIN_MM, high) + 1).min(high);
    if right <= left || bottom <= top {
        return Err(IoError::Invalid("the view is not on the page".to_owned()));
    }
    let (w, h) = (right - left, bottom - top);
    let rect = [left as f64 / across, page.height_mm - bottom as f64 / across, right as f64 / across, page.height_mm - top as f64 / across];

    let mut kept = Mask { w, h, off: vec![false; w * h] };
    let to_px = |p: [f64; 2]| [(p[0] - rect[0]) * across, (rect[3] - p[1]) * across];
    let stamp = |mask: &mut Mask, owned: &Owned, off: bool| {
        let reach = INK_MM * across;
        for l in owned.lines.iter().filter_map(|i| page.lines.get(*i)) {
            mask.line(to_px(l[0]), to_px(l[1]), reach, off);
        }
        for w in owned.curves.iter().filter_map(|i| page.curves.get(*i)).flat_map(|c| c.windows(2)) {
            mask.line(to_px(w[0]), to_px(w[1]), reach, off);
        }
        for s in owned.spans.iter().filter_map(|i| spans.get(*i)) {
            // A box as thick as the text stands, along its middle.
            let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            let tall = sheet_length([s.corners[3][0] - s.corners[0][0], s.corners[3][1] - s.corners[0][1]]);
            mask.line(to_px(mid(s.corners[0], s.corners[3])), to_px(mid(s.corners[1], s.corners[2])), tall * 0.6 * across, off);
        }
    };
    for (_, other) in views.iter().enumerate().filter(|(k, _)| *k != index) {
        stamp(&mut kept, &other.owned, true);
    }
    stamp(&mut kept, &left_out(page, spans, views, rect), true);
    stamp(&mut kept, &view.owned, false);

    let mut ink = vec![0.0f32; w * h];
    for (row, line) in ink.chunks_exact_mut(w).enumerate() {
        let from = ((top + row) * wide + left) * 4;
        let seen = picture.rgba.get(from..from + w * 4).unwrap_or_default();
        for (x, (a, c)) in line.iter_mut().zip(seen.as_chunks::<4>().0).enumerate() {
            let gray = 0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2]);
            let dark = 1.0 - gray / 255.0;
            if dark >= LEAST_INK && !kept.off[row * w + x] {
                *a = dark;
            }
        }
    }
    let edge = spread(&ink, w, h);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for (a, e) in ink.iter().zip(&edge) {
        let under = e * EDGE_ALPHA * (1.0 - a);
        let all = a + under;
        for k in 0..3 {
            let c = if all > 0.0 { (f32::from(INK[k]) * a + f32::from(EDGE[k]) * under) / all } else { 0.0 };
            rgba.push(c.round() as u8);
        }
        rgba.push((all * 255.0).round() as u8);
    }
    let (pw, ph) = (w as u32, h as u32);
    let mut png = Vec::new();
    image::ImageEncoder::write_image(image::codecs::png::PngEncoder::new(&mut png), &rgba, pw, ph, image::ExtendedColorType::Rgba8)
        .map_err(|e| IoError::Invalid(format!("the view's picture could not be written: {e}")))?;
    Ok(Cut { png, pixels: [pw, ph], rect })
}

/// A text of a view with its leader and frame, as strips of the view's picture.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStrips {
    /// The middle of the text on the sheet, millimetres, y up.
    pub middle: [f64; 2],
    /// `[x0, y0, x1, y1, reach]`: ends as fractions of the picture from its top left, and the reach to
    /// each side as one of its width.
    pub strips: Vec<[f64; 5]>,
}

/// How near a line's end a text's leader or frame starts, and the next line of a leader, millimetres.
const LEADER_MM: f64 = 2.5;
const MEETS_MM: f64 = 0.35;
/// The lines a leader has after the one at the text: the shoulder's slanted run, then its arrow.
const LEADER_RUNS: usize = 2;
/// Most lines of one leader and frame.
const MAX_LEADER: usize = 40;

/// Each text of `view` with the lines that belong to it alone: the ones ending at it (a leader, a
/// frame round it) and those that go on from their ends, to where the leader points.
pub fn text_strips(page: &PageLines, spans: &[TextSpan], view: &FoundView, cut: &Cut) -> Vec<TextStrips> {
    let [x0, y0, x1, y1] = cut.rect;
    let (wide, high) = (x1 - x0, y1 - y0);
    if !(wide > 0.0 && high > 0.0) {
        return Vec::new();
    }
    let strip = |a: [f64; 2], b: [f64; 2], reach: f64| [(a[0] - x0) / wide, (y1 - a[1]) / high, (b[0] - x0) / wide, (y1 - b[1]) / high, reach / wide];
    let lines: Vec<[[f64; 2]; 2]> = view.owned.lines.iter().filter_map(|i| page.lines.get(*i)).copied().collect();
    let apart = |a: [f64; 2], b: [f64; 2]| sheet_length([a[0] - b[0], a[1] - b[1]]);
    let mid = |a: [f64; 2], b: [f64; 2]| [f64::midpoint(a[0], b[0]), f64::midpoint(a[1], b[1])];
    view.owned
        .spans
        .iter()
        .filter_map(|i| spans.get(*i))
        .map(|s| {
            let (start, end) = (mid(s.corners[0], s.corners[3]), mid(s.corners[1], s.corners[2]));
            let tall = apart(s.corners[0], s.corners[3]);
            // Off the box round the text, along it and across.
            let long = apart(start, end).max(1e-9);
            let along = [(end[0] - start[0]) / long, (end[1] - start[1]) / long];
            let from_text = |p: [f64; 2]| {
                let d = [p[0] - start[0], p[1] - start[1]];
                let (u, v) = (d[0] * along[0] + d[1] * along[1], (d[0] * along[1] - d[1] * along[0]).abs());
                sheet_length([(-u).max(u - long).max(0.0), (v - tall * 0.5).max(0.0)])
            };
            let mut taken: Vec<usize> = Vec::new();
            let mut ends: Vec<[f64; 2]> = Vec::new();
            for (k, [a, b]) in lines.iter().enumerate() {
                if taken.len() < MAX_LEADER && from_text(*a).min(from_text(*b)) <= LEADER_MM {
                    taken.push(k);
                    ends.extend([*a, *b]);
                }
            }
            // A dimension's line in one piece, its number over or beside it, ends far from the words.
            for (k, l) in lines.iter().enumerate() {
                if taken.len() < MAX_LEADER && !taken.contains(&k) && runs_by(*l, start, end, tall) && between_witnesses(k, &lines) {
                    taken.push(k);
                }
            }
            for _ in 0..LEADER_RUNS {
                let mut next = Vec::new();
                for (k, [a, b]) in lines.iter().enumerate() {
                    if taken.len() < MAX_LEADER && !taken.contains(&k) && ends.iter().any(|e| apart(*e, *a).min(apart(*e, *b)) <= MEETS_MM) {
                        taken.push(k);
                        next.extend([*a, *b]);
                    }
                }
                ends = next;
            }
            let leader = taken.iter().filter_map(|k| lines.get(*k)).map(|[a, b]| strip(*a, *b, INK_MM * 1.6));
            TextStrips { middle: mid(start, end), strips: std::iter::once(strip(start, end, tall * 0.6)).chain(leader).collect() }
        })
        .collect()
}

/// Whether a line passes right by words from `start` to `end`, `tall` high: under, over or beside them.
fn runs_by([a, b]: [[f64; 2]; 2], start: [f64; 2], end: [f64; 2], tall: f64) -> bool {
    let long = sheet_length([b[0] - a[0], b[1] - a[1]]);
    if long <= MEETS_MM {
        return false;
    }
    let way = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
    let at = |p: [f64; 2]| {
        let d = [p[0] - a[0], p[1] - a[1]];
        (d[0] * way[0] + d[1] * way[1], d[0] * way[1] - d[1] * way[0])
    };
    let ((u0, v0), (u1, v1)) = (at(start), at(end));
    let middle = f64::midpoint(u0, u1);
    // The words' own height counts as far as they run along it.
    let along = (u1 - u0).abs() / sheet_length([u1 - u0, v1 - v0]).max(1e-9);
    let off = if v0 * v1 < 0.0 { 0.0 } else { v0.abs().min(v1.abs()) };
    middle >= 0.0 && middle <= long && off <= tall * (1.0 + 0.5 * along)
}

/// Whether line `k` is drawn between two that cross it square and run on past it on both sides: a
/// dimension's line between its witness lines, not an edge of the part, whose neighbours end at it.
fn between_witnesses(k: usize, lines: &[[[f64; 2]; 2]]) -> bool {
    let Some([a, b]) = lines.get(k).copied() else { return false };
    let long = sheet_length([b[0] - a[0], b[1] - a[1]]).max(1e-9);
    let way = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
    let crossed = |p: [f64; 2]| {
        lines.iter().any(|l| {
            let at = l.map(|q| {
                let d = [q[0] - p[0], q[1] - p[1]];
                (d[0] * way[0] + d[1] * way[1], d[0] * way[1] - d[1] * way[0])
            });
            at.iter().all(|(u, _)| u.abs() <= MEETS_MM) && at[0].1.min(at[1].1) < -MEETS_MM && at[0].1.max(at[1].1) > MEETS_MM
        })
    };
    crossed(a) && crossed(b)
}

/// What no view owns and that is not wholly inside the piece cut out: the sheet's border, the
/// title block, a note reaching in. A loose dimension inside stays.
fn left_out(page: &PageLines, spans: &[TextSpan], views: &[FoundView], [x0, y0, x1, y1]: [f64; 4]) -> Owned {
    let inside = |p: &[f64; 2]| p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1;
    let owned =
        |pick: fn(&Owned) -> &Vec<usize>| -> std::collections::BTreeSet<usize> { views.iter().flat_map(|v| pick(&v.owned)).copied().collect() };
    let (lines, curves, texts) = (owned(|o| &o.lines), owned(|o| &o.curves), owned(|o| &o.spans));
    Owned {
        lines: (0..page.lines.len()).filter(|i| !lines.contains(i) && !page.lines[*i].iter().all(inside)).collect(),
        curves: (0..page.curves.len()).filter(|i| !curves.contains(i) && !page.curves[*i].iter().all(inside)).collect(),
        spans: (0..spans.len()).filter(|i| !texts.contains(i) && !spans[*i].corners.iter().all(inside)).collect(),
    }
}

/// The pixels left out of a cut.
struct Mask {
    w: usize,
    h: usize,
    off: Vec<bool>,
}

impl Mask {
    /// Set every pixel within `reach` of the line from `a` to `b`.
    fn line(&mut self, a: [f64; 2], b: [f64; 2], reach: f64, off: bool) {
        if ![a[0], a[1], b[0], b[1], reach].iter().all(|v| v.is_finite()) {
            return;
        }
        let d = [b[0] - a[0], b[1] - a[1]];
        let square = d[0] * d[0] + d[1] * d[1];
        let span =
            |lo: f64, hi: f64, most: usize| ((lo - reach).clamp(0.0, most as f64) as usize, (hi + reach + 1.0).clamp(0.0, most as f64) as usize);
        let (top, bottom) = span(a[1].min(b[1]), a[1].max(b[1]), self.h);
        for y in top..bottom {
            // The part of the line near this row, so a long slanted line is not a whole box.
            let v = y as f64 + 0.5;
            let (from, to) = if d[1].abs() > 1e-9 {
                let at = |v: f64| a[0] + d[0] * ((v - a[1]) / d[1]).clamp(0.0, 1.0);
                (at(v - reach).min(at(v + reach)), at(v - reach).max(at(v + reach)))
            } else {
                (a[0].min(b[0]), a[0].max(b[0]))
            };
            let (left, right) = span(from, to, self.w);
            for x in left..right {
                let p = [x as f64 + 0.5 - a[0], v - a[1]];
                let t = if square > 0.0 { ((p[0] * d[0] + p[1] * d[1]) / square).clamp(0.0, 1.0) } else { 0.0 };
                if sheet_length([p[0] - d[0] * t, p[1] - d[1] * t]) <= reach
                    && let Some(cell) = self.off.get_mut(y * self.w + x)
                {
                    *cell = off;
                }
            }
        }
    }
}

/// The darkest ink within [`EDGE_PX`] of each pixel, along the rows and then the columns.
fn spread(ink: &[f32], w: usize, h: usize) -> Vec<f32> {
    let most = |cells: &[f32]| cells.iter().copied().fold(0.0f32, f32::max);
    let mut rows = vec![0.0f32; ink.len()];
    for (line, out) in ink.chunks_exact(w).zip(rows.chunks_exact_mut(w)) {
        for (x, o) in out.iter_mut().enumerate() {
            *o = most(&line[x.saturating_sub(EDGE_PX)..(x + EDGE_PX + 1).min(w)]);
        }
    }
    let mut out = vec![0.0f32; ink.len()];
    for (y, line) in out.chunks_exact_mut(w).enumerate() {
        for row in y.saturating_sub(EDGE_PX)..(y + EDGE_PX + 1).min(h) {
            for (o, v) in line.iter_mut().zip(&rows[row * w..(row + 1) * w]) {
                *o = o.max(*v);
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "print_cut_tests.rs"]
mod tests;
