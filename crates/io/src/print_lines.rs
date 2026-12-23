//! The line work of a print's page: every stroke and outline a CAD program drew, as straight lines,
//! circles and sampled curves in millimetres on the sheet as viewed (from its lower-left corner, y
//! up). [`crate::print_views`] finds the part's views in it; the text is [`crate::print_read`]'s.
//!
//! A customer's print is hostile input: the reading runs on its own thread with a large stack, a
//! panic in it becomes an error, and every count and depth is capped.

use lopdf::content::Content;
use lopdf::{Dictionary, Document, LoadOptions, Object};

use crate::print_read::{
    IDENTITY, MAX_DOCUMENT_BYTES, MAX_FORM_DEPTH, MAX_OPERATIONS, MAX_STREAM_BYTES, Matrix, READ_STACK_BYTES, Sheet, apply, deref, dict_of,
    get_dict, inherited, matrix_of, number, sheet_length, then,
};
use crate::{IoError, Result};

/// The most lines and curves kept of one page; the rest are not read.
pub const MAX_LINES: usize = 400_000;
/// Chords a curve is sampled at.
const CURVE_CHORDS: usize = 12;
/// How far a curve's samples may be off a circle that stands for it, millimetres on the sheet.
const CIRCLE_TOL_MM: f64 = 0.04;
/// The least and most radius of a circle kept, millimetres on the sheet.
const CIRCLE_RADII_MM: [f64; 2] = [0.4, 1_000.0];
/// Fewest chords of an outline that may stand for a circle drawn as short lines.
const CHORDED_CIRCLE: usize = 12;

/// A page's line work, millimetres on the sheet as viewed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageLines {
    pub width_mm: f64,
    pub height_mm: f64,
    /// Straight lines, end to end.
    pub lines: Vec<[[f64; 2]; 2]>,
    /// Curves, as points along them.
    pub curves: Vec<Vec<[f64; 2]>>,
    /// The circles the curves lie on: centre and radius, one each.
    pub circles: Vec<([f64; 2], f64)>,
    /// Lines past [`MAX_LINES`] or parts that could not be opened: the page was read in part.
    pub cut_short: bool,
}

/// Read the line work of page `page` (from 1).
pub fn read_page_lines(bytes: &[u8], page: u32) -> Result<PageLines> {
    let unreadable = |why: &str| IoError::Invalid(format!("the print's lines could not be read{why}"));
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("print-lines".to_owned())
            .stack_size(READ_STACK_BYTES)
            .spawn_scoped(scope, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_unguarded(bytes, page))));
        match worker {
            Ok(handle) => match handle.join() {
                Ok(Ok(read)) => read,
                _ => Err(unreadable("")),
            },
            Err(e) => Err(unreadable(&format!(": {e}"))),
        }
    })
}

fn read_unguarded(bytes: &[u8], page_number: u32) -> Result<PageLines> {
    let options = LoadOptions::with_max_decompressed_size(MAX_STREAM_BYTES);
    let doc = Document::load_mem_with_options(bytes, options).map_err(|e| IoError::Invalid(format!("this PDF could not be read: {e}")))?;
    let Some(&id) = doc.get_pages().get(&page_number) else {
        return Err(IoError::Invalid(format!("the print has no page {page_number}")));
    };
    let page = doc.get_dictionary(id).ok();
    let sheet = Sheet::of(&doc, page);
    let resources = page.and_then(|p| inherited(&doc, p, b"Resources")).and_then(|o| dict_of(&doc, o));
    let content = doc
        .get_page_content_with_limit(id, MAX_STREAM_BYTES)
        .map_err(|e| IoError::Invalid(format!("page {page_number}'s content would not open: {e}")))?;
    let (width_mm, height_mm) = sheet.size_mm();
    let out = PageLines { width_mm, height_mm, ..PageLines::default() };
    let mut reader = Reader { doc: &doc, sheet: &sheet, operations: 0, inflated: content.len(), out };
    reader.run(&content, resources, IDENTITY, 0);
    let mut out = reader.out;
    // One circle a place, however many arcs or passes drew it.
    out.circles.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])).then(a.1.total_cmp(&b.1)));
    out.circles.dedup_by(|a, b| (a.0[0] - b.0[0]).abs() < 0.1 && (a.0[1] - b.0[1]).abs() < 0.1 && (a.1 - b.1).abs() < 0.1);
    Ok(out)
}

struct Reader<'a> {
    doc: &'a Document,
    sheet: &'a Sheet,
    operations: usize,
    inflated: usize,
    out: PageLines,
}

/// The path being drawn: its outlines, points on the sheet; a curve's points are its own piece.
#[derive(Default)]
struct Path {
    start: Option<[f64; 2]>,
    at: Option<[f64; 2]>,
    lines: Vec<[[f64; 2]; 2]>,
    /// Where each outline's lines start in `lines`.
    outlines: Vec<usize>,
    curves: Vec<Vec<[f64; 2]>>,
}

impl<'a> Reader<'a> {
    fn full(&self, path: &Path) -> bool {
        self.out.lines.len() + self.out.curves.len() + path.lines.len() + path.curves.len() >= MAX_LINES
    }

    fn run(&mut self, content: &[u8], resources: Option<&'a Dictionary>, ctm: Matrix, depth: usize) {
        let Ok(content) = Content::decode(content) else {
            self.out.cut_short = true;
            return;
        };
        let mut ctm = ctm;
        let mut stack: Vec<Matrix> = Vec::new();
        let mut path = Path::default();
        for op in &content.operations {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS || self.full(&path) {
                self.out.cut_short = true;
                return;
            }
            let num = |i: usize| op.operands.get(i).and_then(number);
            let sheet = self.sheet;
            let point = |m: &Matrix, i: usize| Some(sheet.view(apply(m, [num(i)?, num(i + 1)?]))).filter(|p| p.iter().all(|v| v.is_finite()));
            match op.operator.as_str() {
                "q" if stack.len() < 256 => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap_or(ctm),
                "cm" => {
                    if let Some(m) = matrix_of(&op.operands) {
                        ctm = then(&m, &ctm);
                    }
                }
                "m" => {
                    path.start = point(&ctm, 0);
                    path.at = path.start;
                    path.outlines.push(path.lines.len());
                }
                "l" => {
                    let to = point(&ctm, 0);
                    if let (Some(a), Some(b)) = (path.at, to) {
                        path.lines.push([a, b]);
                    }
                    path.at = to;
                }
                "c" | "v" | "y" => {
                    let controls = match op.operator.as_str() {
                        "c" => (point(&ctm, 0), point(&ctm, 2), point(&ctm, 4)),
                        "v" => (path.at, point(&ctm, 0), point(&ctm, 2)),
                        _ => (point(&ctm, 0), point(&ctm, 2), point(&ctm, 2)),
                    };
                    if let (Some(p0), (Some(p1), Some(p2), Some(p3))) = (path.at, controls) {
                        path.curves.push(cubic(p0, p1, p2, p3));
                    }
                    path.at = controls.2;
                }
                "h" => {
                    if let (Some(a), Some(b)) = (path.at, path.start) {
                        path.lines.push([a, b]);
                    }
                    path.at = path.start;
                }
                "re" => {
                    let (Some(x), Some(y), Some(w), Some(h)) = (num(0), num(1), num(2), num(3)) else { continue };
                    let c = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| sheet.view(apply(&ctm, p)));
                    if c.iter().flatten().all(|v| v.is_finite()) {
                        path.outlines.push(path.lines.len());
                        path.lines.extend([[c[0], c[1]], [c[1], c[2]], [c[2], c[3]], [c[3], c[0]]]);
                    }
                    path.start = Some(c[0]);
                    path.at = Some(c[0]);
                }
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                    if matches!(op.operator.as_str(), "s" | "b" | "b*")
                        && let (Some(a), Some(b)) = (path.at, path.start)
                    {
                        path.lines.push([a, b]);
                    }
                    self.keep(std::mem::take(&mut path));
                }
                // A path only used to clip draws nothing.
                "n" => path = Path::default(),
                "Do" => self.form(op.operands.first(), resources, &ctm, depth),
                _ => {}
            }
        }
    }

    /// A form drawn by reference: its own content, placed.
    fn form(&mut self, name: Option<&Object>, resources: Option<&'a Dictionary>, ctm: &Matrix, depth: usize) {
        let doc = self.doc;
        let Some(name) = name.and_then(|o| o.as_name().ok()) else { return };
        let object = resources.and_then(|r| get_dict(doc, r, b"XObject")).and_then(|x| x.get(name).ok()).and_then(|o| deref(doc, o));
        let Some(Object::Stream(stream)) = object else { return };
        if stream.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) != Some(b"Form") {
            return;
        }
        if depth >= MAX_FORM_DEPTH || self.inflated >= MAX_DOCUMENT_BYTES {
            self.out.cut_short = true;
            return;
        }
        let matrix = stream
            .dict
            .get(b"Matrix")
            .ok()
            .and_then(|o| deref(doc, o))
            .and_then(|o| o.as_array().ok())
            .and_then(|a| matrix_of(a))
            .unwrap_or(IDENTITY);
        let inner = get_dict(doc, &stream.dict, b"Resources").or(resources);
        let data = match stream.decompressed_content_with_limit(MAX_STREAM_BYTES) {
            Ok(d) => d,
            Err(_) if stream.dict.get(b"Filter").is_err() => stream.content.clone(),
            Err(_) => {
                self.out.cut_short = true;
                return;
            }
        };
        self.inflated = self.inflated.saturating_add(data.len());
        self.run(&data, inner, then(&matrix, ctm), depth + 1);
    }

    /// A path that was stroked or filled, onto the page's line work.
    fn keep(&mut self, path: Path) {
        for curve in &path.curves {
            if let Some(circle) = circle_of(curve) {
                self.out.circles.push(circle);
            }
        }
        // An outline of many short lines round a circle is a circle some programs draw that way.
        let ends = path.outlines.iter().skip(1).copied().chain([path.lines.len()]);
        for (&from, to) in path.outlines.iter().zip(ends) {
            let Some(outline) = path.lines.get(from..to).filter(|o| o.len() >= CHORDED_CIRCLE) else { continue };
            let points: Vec<[f64; 2]> = outline.iter().map(|l| l[0]).collect();
            if let Some(circle) = circle_of(&points) {
                self.out.circles.push(circle);
            }
        }
        self.out.lines.extend(path.lines);
        self.out.curves.extend(path.curves);
    }
}

/// Points along a cubic, ends included.
fn cubic(p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2]) -> Vec<[f64; 2]> {
    (0..=CURVE_CHORDS)
        .map(|k| {
            let t = k as f64 / CURVE_CHORDS as f64;
            let mix = |a: [f64; 2], b: [f64; 2]| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let (a, b, c) = (mix(p0, p1), mix(p1, p2), mix(p2, p3));
            mix(mix(a, b), mix(b, c))
        })
        .collect()
}

/// The circle `points` lie on, within [`CIRCLE_TOL_MM`].
fn circle_of(points: &[[f64; 2]]) -> Option<([f64; 2], f64)> {
    let n = points.len();
    let (a, b, c) = (*points.first()?, *points.get(n / 3)?, *points.get(2 * n / 3)?);
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
    let cross = 2.0 * (u[0] * v[1] - u[1] * v[0]);
    if !(cross.abs() > 1e-6) {
        return None;
    }
    let (uu, vv) = (u[0] * u[0] + u[1] * u[1], v[0] * v[0] + v[1] * v[1]);
    let from_a = [(v[1] * uu - u[1] * vv) / cross, (u[0] * vv - v[0] * uu) / cross];
    let center = [a[0] + from_a[0], a[1] + from_a[1]];
    let radius = sheet_length(from_a);
    let on = |p: &[f64; 2]| (sheet_length([p[0] - center[0], p[1] - center[1]]) - radius).abs() <= CIRCLE_TOL_MM;
    ((CIRCLE_RADII_MM[0]..=CIRCLE_RADII_MM[1]).contains(&radius) && points.iter().all(on)).then_some((center, radius))
}

#[cfg(test)]
#[path = "print_lines_tests.rs"]
mod tests;
