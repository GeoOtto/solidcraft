//! A customer's print read as text: the text a CAD program wrote into a drawing PDF, each piece
//! with where it sits on the sheet, as the first step of turning the print's callouts into a
//! numbered feature list (cam-plan "Plan - Imported curves, scribing, PMI and found threads",
//! piece E2).
//!
//! - **What is read:** the text-showing operators of every page's content and of every form it
//!   draws, through the PDF's own text state (font, size, spacing, scaling, rise, text and
//!   graphics matrices). Each glyph is decoded to Unicode by the font's `ToUnicode` CMap, else its
//!   `Encoding`, and placed by its width from the font's `Widths` / `W` (a missing width counts as
//!   half an em).
//! - **Spans:** glyphs that follow on along one baseline at one size join into a span; a gap of a
//!   fifth of an em or more becomes a space, and a gap past [`SPAN_BREAK_EMS`] (or a jump off the
//!   line) starts a new span. Spans are not yet callouts: grouping them is the next step.
//! - **Where:** millimetres on the sheet as it is viewed (the page's `Rotate` applied), from its
//!   lower-left corner, with the angle the text reads along, counter-clockwise from the sheet's
//!   x axis.
//! - **Nothing is guessed:** a page with no text but pictures is reported as such ([`PrintPage::images`]),
//!   for reading as a picture later. Text drawn as lines (some CAD programs stroke their dimension
//!   text) is not text, and the page then shows few spans.
//!
//! The file is hostile input: every count, depth and decompressed size is capped, and a part
//! that cannot be read is skipped and counted, never a crash.

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, LoadOptions, Object};
use serde::Serialize;

use crate::{IoError, Result};

/// Millimetres to a PDF point.
pub(crate) const MM_PER_PT: f64 = 25.4 / 72.0;
/// The most bytes one stream may inflate to.
pub(crate) const MAX_STREAM_BYTES: usize = 64 << 20;
/// The most page and form content a whole print may inflate to; pages past it are not read.
pub(crate) const MAX_DOCUMENT_BYTES: usize = 512 << 20;
/// The reading thread's stack: deep nesting in a broken file must not overflow it.
pub(crate) const READ_STACK_BYTES: usize = 64 << 20;
/// The most pages read.
const MAX_PAGES: usize = 200;
/// The most operators read on one page, forms included.
pub(crate) const MAX_OPERATIONS: usize = 4_000_000;
/// The deepest nesting of forms followed.
pub(crate) const MAX_FORM_DEPTH: usize = 8;
/// The most pictures one page's placements are kept for.
const MAX_PICTURES: usize = 1_000;
/// The most glyphs kept on one page.
const MAX_GLYPHS: usize = 500_000;
/// A gap along the baseline this many ems or more starts a new span.
pub const SPAN_BREAK_EMS: f64 = 1.0;
/// A gap along the baseline this many ems or more is a space within a span.
const SPACE_EMS: f64 = 0.2;
/// A glyph this many ems off the running baseline starts a new span.
const OFF_LINE_EMS: f64 = 0.25;
/// Two glyphs whose directions differ by more than this many degrees are in different spans.
const SAME_DIRECTION_DEG: f64 = 2.0;
/// Two glyphs whose sizes differ by more than this share are in different spans.
const SAME_SIZE_SHARE: f64 = 0.15;
/// The part of an em above and below the baseline a span's box covers.
const ASCENT_EMS: f64 = 0.8;
pub(crate) const DESCENT_EMS: f64 = 0.2;

/// A print's text, page by page.
#[derive(Clone, Debug, Serialize)]
pub struct PrintText {
    pub pages: Vec<PrintPage>,
    /// Pages past [`MAX_PAGES`], or past the print's total content limit, not read.
    pub pages_not_read: usize,
    /// Why pages were left unread, when they were.
    pub skipped: Vec<String>,
}

/// One page of a print.
#[derive(Clone, Debug, Serialize)]
pub struct PrintPage {
    /// The page's number, from 1.
    pub number: u32,
    /// The sheet's size as viewed, millimetres.
    pub width_mm: f64,
    pub height_mm: f64,
    /// The page's `Rotate`, degrees clockwise (0, 90, 180 or 270).
    pub rotate: i64,
    pub spans: Vec<TextSpan>,
    /// How many pictures the page draws: a page with pictures and no spans is a scan.
    pub images: usize,
    /// What could not be read on the page (an unknown font, a form that would not parse...).
    pub skipped: Vec<String>,
}

/// A piece of text on one baseline.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextSpan {
    pub text: String,
    /// Where the baseline starts, millimetres from the sheet's lower-left corner.
    pub at: [f64; 2],
    /// The direction the text reads along, degrees counter-clockwise from the sheet's x axis, in
    /// (-180, 180].
    pub angle: f64,
    /// The text's size (its em), millimetres.
    pub size: f64,
    /// How far the text runs along its baseline, millimetres.
    pub length: f64,
    /// The span's box: baseline start below, baseline end below, end above, start above.
    pub corners: [[f64; 2]; 4],
    /// The callout a scan's reader put this span in, when it said: spans with one number are
    /// read as one callout and never joined with others. `None` on a text layer, where callouts
    /// are found by nearness.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
}

/// Read the text of every page of a PDF.
///
/// A customer's print is hostile input: the PDF library runs on its own thread with a large
/// stack, and a panic in it becomes an error, never a crash.
pub fn read_print_text(bytes: &[u8]) -> Result<PrintText> {
    read_print_text_with(bytes, &|_, _| true)
}

/// [`read_print_text`], calling `page` with each page's place and how many there are before it is
/// read; `false` from it gives up.
pub fn read_print_text_with(bytes: &[u8], page: &(dyn Fn(usize, usize) -> bool + Sync)) -> Result<PrintText> {
    let unreadable = || IoError::Invalid("this PDF could not be read".to_owned());
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("print-read".to_owned())
            .stack_size(READ_STACK_BYTES)
            .spawn_scoped(scope, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_unguarded(bytes, page))));
        match worker {
            Ok(handle) => match handle.join() {
                Ok(Ok(read)) => read,
                _ => Err(unreadable()),
            },
            Err(e) => Err(IoError::Invalid(format!("this PDF could not be read: {e}"))),
        }
    })
}

fn read_unguarded(bytes: &[u8], page: &(dyn Fn(usize, usize) -> bool + Sync)) -> Result<PrintText> {
    let options = LoadOptions::with_max_decompressed_size(MAX_STREAM_BYTES);
    let doc = Document::load_mem_with_options(bytes, options).map_err(|e| IoError::Invalid(format!("this PDF could not be read: {e}")))?;
    let page_ids = doc.get_pages();
    let mut pages = Vec::new();
    let mut skipped = Vec::new();
    let mut inflated = 0usize;
    let mut not_read = page_ids.len().saturating_sub(MAX_PAGES);
    if not_read > 0 {
        skipped.push(format!("{not_read} pages past the first {MAX_PAGES} were not read"));
    }
    let wanted: Vec<(u32, lopdf::ObjectId)> = page_ids.iter().take(MAX_PAGES).map(|(n, id)| (*n, *id)).collect();
    for (k, &(number, id)) in wanted.iter().enumerate() {
        if inflated >= MAX_DOCUMENT_BYTES {
            let left: Vec<String> = wanted[k..].iter().map(|(n, _)| n.to_string()).collect();
            skipped.push(format!("pages {} were not read: the print's drawing passed {} MB", left.join(", "), MAX_DOCUMENT_BYTES >> 20));
            not_read += left.len();
            break;
        }
        if !page(k + 1, wanted.len()) {
            return Err(IoError::Invalid("stopped".to_owned()));
        }
        pages.push(read_page(&doc, number, id, &mut inflated));
    }
    Ok(PrintText { pages, pages_not_read: not_read, skipped })
}

/// A 2D affine matrix `[a b c d e f]`, PDF's row-vector convention.
pub(crate) type Matrix = [f64; 6];
pub(crate) const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` then `n`: a point is taken through `m` first.
pub(crate) fn then(m: &Matrix, n: &Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

pub(crate) fn apply(m: &Matrix, p: [f64; 2]) -> [f64; 2] {
    [p[0] * m[0] + p[1] * m[2] + m[4], p[0] * m[1] + p[1] * m[3] + m[5]]
}

pub(crate) fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

pub(crate) fn matrix_of(operands: &[Object]) -> Option<Matrix> {
    if operands.len() != 6 {
        return None;
    }
    let mut m = IDENTITY;
    for (slot, o) in m.iter_mut().zip(operands) {
        *slot = number(o)?;
    }
    Some(m)
}

pub(crate) fn deref<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Object> {
    match o {
        Object::Reference(id) => doc.get_object(*id).ok(),
        other => Some(other),
    }
}

pub(crate) fn dict_of<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, o)? {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

pub(crate) fn get_dict<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    dict_of(doc, d.get(key).ok()?)
}

/// A page attribute, inherited from its parents when the page itself has none.
pub(crate) fn inherited<'a>(doc: &'a Document, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut node = page;
    for _ in 0..32 {
        if let Ok(o) = node.get(key) {
            return deref(doc, o);
        }
        node = get_dict(doc, node, b"Parent")?;
    }
    None
}

/// A font as text reading needs it.
struct Font<'a> {
    encoding: Option<Encoding<'a>>,
    /// Bytes to one code: 1 for a simple font, 2 for a composite one.
    code_bytes: usize,
    /// Glyph widths in glyph space thousandths: (first code, widths) for a simple font.
    first: i64,
    widths: Vec<f64>,
    /// A composite font's widths by code ranges, and its default width.
    cid_widths: Vec<(i64, i64, f64)>,
    default_width: f64,
    /// A Type 3 font's glyph-space-to-text-space scale (its `FontMatrix`'s a, times 1000).
    type3_scale: Option<f64>,
    /// A drafting-symbol font that puts its symbols on plain letters ([`gdt_symbol`]).
    gdt: bool,
}

impl<'a> Font<'a> {
    fn read(doc: &'a Document, dict: &'a Dictionary) -> Font<'a> {
        let subtype = dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()).unwrap_or(b"");
        let composite = subtype == b"Type0";
        let encoding = dict.get_font_encoding_with_limit(doc, MAX_STREAM_BYTES).ok();
        let first = dict.get(b"FirstChar").ok().and_then(|o| deref(doc, o)).and_then(number).map_or(0, |v| v as i64);
        let widths = dict
            .get(b"Widths")
            .ok()
            .and_then(|o| deref(doc, o))
            .and_then(|o| o.as_array().ok())
            .map(|a| a.iter().map(|w| deref(doc, w).and_then(number).unwrap_or(0.0)).collect())
            .unwrap_or_default();
        let mut cid_widths = Vec::new();
        let mut default_width = 500.0;
        if composite {
            let descendant = dict
                .get(b"DescendantFonts")
                .ok()
                .and_then(|o| deref(doc, o))
                .and_then(|o| o.as_array().ok())
                .and_then(|a| a.first())
                .and_then(|o| dict_of(doc, o));
            if let Some(cid) = descendant {
                default_width = cid.get(b"DW").ok().and_then(|o| deref(doc, o)).and_then(number).unwrap_or(1000.0);
                if let Some(w) = cid.get(b"W").ok().and_then(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) {
                    cid_widths = cid_width_ranges(doc, w);
                }
            }
        }
        let type3_scale = (subtype == b"Type3").then(|| {
            dict.get(b"FontMatrix")
                .ok()
                .and_then(|o| deref(doc, o))
                .and_then(|o| o.as_array().ok())
                .and_then(|a| a.first())
                .and_then(number)
                .map_or(1.0, |a| a * 1000.0)
        });
        let base = dict.get(b"BaseFont").ok().and_then(|o| o.as_name().ok()).unwrap_or(b"");
        let base = String::from_utf8_lossy(base);
        // A subset font's name is `ABCDEF+Name`.
        let gdt = base.rsplit('+').next().is_some_and(is_gdt_font);
        Font { encoding, code_bytes: if composite { 2 } else { 1 }, first, widths, cid_widths, default_width, type3_scale, gdt }
    }

    /// A code's width in text space ems.
    fn width(&self, code: i64) -> f64 {
        let raw = if self.code_bytes == 2 {
            self.cid_widths.iter().find(|(lo, hi, _)| (*lo..=*hi).contains(&code)).map_or(self.default_width, |(_, _, w)| *w)
        } else {
            usize::try_from(code - self.first).ok().and_then(|i| self.widths.get(i).copied()).unwrap_or(500.0)
        };
        let ems = raw / 1000.0 * self.type3_scale.unwrap_or(1.0);
        if ems.is_finite() { ems } else { 0.5 }
    }

    fn text(&self, bytes: &[u8]) -> String {
        let decoded = self.encoding.as_ref().and_then(|e| e.bytes_to_string(bytes).ok());
        let text = decoded.unwrap_or_else(|| bytes.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '\u{FFFD}' }).collect());
        if self.gdt { text.chars().map(gdt_symbol).collect() } else { text }
    }
}

/// Is this the name of a drafting-symbol font that draws its symbols on plain letters? Measured
/// on the shop's prints (2026-12-09): an Autodesk program's `AIGDT` font whose ToUnicode maps its
/// diameter sign to `n`, plus-minus to `` ` `` and degree to `~`.
fn is_gdt_font(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper == "AIGDT" || upper.starts_with("AIGDT,") || upper.starts_with("AIGDT-")
}

/// The symbol a drafting-symbol font draws on a letter. Diameter, plus-minus and degree were seen
/// on the shop's prints; the other letters follow the symbol table such fonts publish, and are
/// still only read text until a person accepts the callout. Capitals and digits are text in that
/// font too (a "THRU" set partly in it reads as "THRU").
fn gdt_symbol(c: char) -> char {
    match c {
        'n' => '\u{2300}', // diameter
        '`' => '\u{00B1}', // plus or minus
        '~' => '\u{00B0}', // degree
        'v' => '\u{2334}', // counterbore
        'w' => '\u{2335}', // countersink
        'x' => '\u{21A7}', // depth
        'j' => '\u{2316}', // position
        'c' => '\u{23E5}', // flatness
        'f' => '\u{2225}', // parallelism
        'b' => '\u{27C2}', // perpendicularity
        'a' => '\u{2220}', // angularity
        'e' => '\u{25CB}', // circularity
        'g' => '\u{232D}', // cylindricity
        'u' => '\u{23E4}', // straightness
        'd' => '\u{2313}', // profile of a surface
        'k' => '\u{2312}', // profile of a line
        'r' => '\u{25CE}', // concentricity
        'i' => '\u{232F}', // symmetry
        'h' => '\u{2197}', // circular runout
        't' => '\u{2330}', // total runout
        'm' => '\u{24C2}', // maximum material
        'l' => '\u{24C1}', // least material
        'p' => '\u{24C5}', // projected tolerance zone
        other => other,
    }
}

/// A `W` array: `c [w1 w2 ...]` and `c_first c_last w` entries.
fn cid_width_ranges(doc: &Document, w: &[Object]) -> Vec<(i64, i64, f64)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < w.len() && out.len() < 65_536 {
        let Some(start) = w.get(i).and_then(|o| deref(doc, o)).and_then(number) else { break };
        match w.get(i + 1).and_then(|o| deref(doc, o)) {
            Some(Object::Array(list)) => {
                for (k, v) in list.iter().enumerate() {
                    let code = start as i64 + k as i64;
                    out.push((code, code, deref(doc, v).and_then(number).unwrap_or(0.0)));
                }
                i += 2;
            }
            Some(o) => {
                let (Some(last), Some(width)) = (number(o), w.get(i + 2).and_then(|o| deref(doc, o)).and_then(number)) else { break };
                out.push((start as i64, last as i64, width));
                i += 3;
            }
            None => break,
        }
    }
    out
}

/// One glyph placed on the page, in points before the page's rotation.
#[derive(Clone, Debug)]
struct Glyph {
    text: String,
    /// Baseline start and end, and the em's up vector.
    start: [f64; 2],
    end: [f64; 2],
    up: [f64; 2],
}

#[derive(Clone)]
struct TextState {
    font: Option<Vec<u8>>,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
}

impl Default for TextState {
    fn default() -> Self {
        TextState { font: None, size: 0.0, char_spacing: 0.0, word_spacing: 0.0, scale: 1.0, leading: 0.0, rise: 0.0 }
    }
}

struct PageReader<'a> {
    doc: &'a Document,
    glyphs: Vec<Glyph>,
    images: usize,
    /// Each picture drawn by reference: its placement (image space to page points) and its object.
    pictures: Vec<(Matrix, lopdf::ObjectId)>,
    operations: usize,
    skipped: Vec<String>,
    /// Content inflated so far in the whole print, bytes.
    inflated: usize,
}

impl<'a> PageReader<'a> {
    fn skip(&mut self, why: String) {
        if self.skipped.len() < 50 && !self.skipped.contains(&why) {
            self.skipped.push(why);
        }
    }

    fn run(&mut self, content: &[u8], resources: Option<&'a Dictionary>, ctm: Matrix, depth: usize) {
        let ops = match Content::decode(content) {
            Ok(c) => c.operations,
            Err(e) => {
                self.skip(format!("a content stream would not parse: {e}"));
                return;
            }
        };
        let mut fonts: Vec<(Vec<u8>, Font<'a>)> = Vec::new();
        let mut stack: Vec<(Matrix, TextState)> = Vec::new();
        let mut ctm = ctm;
        let mut ts = TextState::default();
        let mut tm = IDENTITY;
        let mut tlm = IDENTITY;
        for Operation { operator, operands } in &ops {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS {
                self.skip(format!("the page has more than {MAX_OPERATIONS} drawing steps; the rest were not read"));
                return;
            }
            let num = |i: usize| operands.get(i).and_then(number);
            match operator.as_str() {
                "q" => {
                    if stack.len() < 256 {
                        stack.push((ctm, ts.clone()));
                    }
                }
                "Q" => {
                    if let Some((m, t)) = stack.pop() {
                        ctm = m;
                        ts = t;
                    }
                }
                "cm" => {
                    if let Some(m) = matrix_of(operands) {
                        ctm = then(&m, &ctm);
                    }
                }
                "BT" => {
                    tm = IDENTITY;
                    tlm = IDENTITY;
                }
                "Tf" => {
                    ts.font = operands.first().and_then(|o| o.as_name().ok()).map(<[u8]>::to_vec);
                    ts.size = num(1).unwrap_or(0.0);
                }
                "Tc" => ts.char_spacing = num(0).unwrap_or(0.0),
                "Tw" => ts.word_spacing = num(0).unwrap_or(0.0),
                "Tz" => ts.scale = num(0).unwrap_or(100.0) / 100.0,
                "TL" => ts.leading = num(0).unwrap_or(0.0),
                "Ts" => ts.rise = num(0).unwrap_or(0.0),
                "Td" | "TD" => {
                    let (tx, ty) = (num(0).unwrap_or(0.0), num(1).unwrap_or(0.0));
                    if operator == "TD" {
                        ts.leading = -ty;
                    }
                    tlm = then(&[1.0, 0.0, 0.0, 1.0, tx, ty], &tlm);
                    tm = tlm;
                }
                "Tm" => {
                    if let Some(m) = matrix_of(operands) {
                        tlm = m;
                        tm = m;
                    }
                }
                "T*" => {
                    tlm = then(&[1.0, 0.0, 0.0, 1.0, 0.0, -ts.leading], &tlm);
                    tm = tlm;
                }
                "Tj" | "'" | "\"" | "TJ" => {
                    if operator == "'" || operator == "\"" {
                        if operator == "\"" {
                            ts.word_spacing = num(0).unwrap_or(ts.word_spacing);
                            ts.char_spacing = num(1).unwrap_or(ts.char_spacing);
                        }
                        tlm = then(&[1.0, 0.0, 0.0, 1.0, 0.0, -ts.leading], &tlm);
                        tm = tlm;
                    }
                    let Some(name) = ts.font.clone() else { continue };
                    if !fonts.iter().any(|(n, _)| *n == name) {
                        let dict = resources.and_then(|r| get_dict(self.doc, r, b"Font")).and_then(|f| get_dict(self.doc, f, &name));
                        match dict {
                            Some(d) => fonts.push((name.clone(), Font::read(self.doc, d))),
                            None => {
                                self.skip(format!("the font {} is not in the page's resources", String::from_utf8_lossy(&name)));
                                continue;
                            }
                        }
                    }
                    let Some(font) = fonts.iter().find(|(n, _)| *n == name).map(|(_, f)| f) else { continue };
                    let pieces: Vec<&Object> = if operator == "TJ" {
                        operands.first().and_then(|o| o.as_array().ok()).map(|a| a.iter().collect()).unwrap_or_default()
                    } else {
                        operands.last().into_iter().collect()
                    };
                    for piece in pieces {
                        match piece {
                            Object::String(bytes, _) => {
                                for code in bytes.chunks(font.code_bytes) {
                                    let value = code.iter().fold(0i64, |v, &b| (v << 8) | i64::from(b));
                                    let w0 = font.width(value);
                                    let trm = then(&[ts.size * ts.scale, 0.0, 0.0, ts.size, 0.0, ts.rise], &then(&tm, &ctm));
                                    let start = apply(&trm, [0.0, 0.0]);
                                    let end = apply(&trm, [w0, 0.0]);
                                    let top = apply(&trm, [0.0, 1.0]);
                                    if self.glyphs.len() < MAX_GLYPHS && ts.size != 0.0 {
                                        self.glyphs.push(Glyph { text: font.text(code), start, end, up: [top[0] - start[0], top[1] - start[1]] });
                                    }
                                    let space = if font.code_bytes == 1 && value == 32 { ts.word_spacing } else { 0.0 };
                                    let tx = (w0 * ts.size + ts.char_spacing + space) * ts.scale;
                                    tm = then(&[1.0, 0.0, 0.0, 1.0, tx, 0.0], &tm);
                                }
                            }
                            other => {
                                if let Some(adjust) = number(other) {
                                    let tx = -adjust / 1000.0 * ts.size * ts.scale;
                                    tm = then(&[1.0, 0.0, 0.0, 1.0, tx, 0.0], &tm);
                                }
                            }
                        }
                    }
                }
                "Do" => {
                    let Some(name) = operands.first().and_then(|o| o.as_name().ok()) else { continue };
                    let Some(object) = resources.and_then(|r| get_dict(self.doc, r, b"XObject")).and_then(|x| x.get(name).ok()) else {
                        continue;
                    };
                    let Some(Object::Stream(stream)) = deref(self.doc, object) else { continue };
                    let subtype = stream.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()).unwrap_or(b"");
                    if subtype == b"Image" {
                        self.images += 1;
                        if let Object::Reference(id) = object
                            && self.pictures.len() < MAX_PICTURES
                        {
                            self.pictures.push((ctm, *id));
                        }
                    } else if subtype == b"Form" {
                        if depth >= MAX_FORM_DEPTH {
                            self.skip("forms nest too deep; the deepest were not read".to_owned());
                            continue;
                        }
                        let matrix = stream
                            .dict
                            .get(b"Matrix")
                            .ok()
                            .and_then(|o| deref(self.doc, o))
                            .and_then(|o| o.as_array().ok())
                            .and_then(|a| matrix_of(a))
                            .unwrap_or(IDENTITY);
                        let inner = get_dict(self.doc, &stream.dict, b"Resources").or(resources);
                        if self.inflated >= MAX_DOCUMENT_BYTES {
                            self.skip(format!("forms past the print's {} MB limit were not read", MAX_DOCUMENT_BYTES >> 20));
                            continue;
                        }
                        let data = match stream.decompressed_content_with_limit(MAX_STREAM_BYTES) {
                            Ok(d) => d,
                            Err(_) if stream.dict.get(b"Filter").is_err() => stream.content.clone(),
                            Err(e) => {
                                self.skip(format!("a form would not open: {e}"));
                                continue;
                            }
                        };
                        self.inflated = self.inflated.saturating_add(data.len());
                        self.run(&data, inner, then(&matrix, &ctm), depth + 1);
                    }
                }
                "BI" => self.images += 1,
                _ => {}
            }
        }
    }
}

/// A page's sheet: its box in points and its turn, to take points to millimetres as viewed.
pub(crate) struct Sheet {
    x0: f64,
    y0: f64,
    w: f64,
    h: f64,
    rotate: i64,
}

impl Sheet {
    pub(crate) fn of(doc: &Document, page: Option<&Dictionary>) -> Sheet {
        let media = page
            .and_then(|p| inherited(doc, p, b"CropBox").or_else(|| inherited(doc, p, b"MediaBox")))
            .and_then(|o| o.as_array().ok())
            .map(|a| a.iter().filter_map(|o| deref(doc, o).and_then(number)).collect::<Vec<_>>())
            .filter(|v| v.len() == 4)
            .unwrap_or_else(|| vec![0.0, 0.0, 612.0, 792.0]);
        let rotate = page.and_then(|p| inherited(doc, p, b"Rotate")).and_then(number).map_or(0, |r| (r as i64).rem_euclid(360) / 90 * 90);
        Sheet { x0: media[0].min(media[2]), y0: media[1].min(media[3]), w: (media[2] - media[0]).abs(), h: (media[3] - media[1]).abs(), rotate }
    }

    /// A point before rotation to millimetres as viewed.
    pub(crate) fn view(&self, p: [f64; 2]) -> [f64; 2] {
        let (x, y) = (p[0] - self.x0, p[1] - self.y0);
        let v = match self.rotate {
            90 => [y, self.w - x],
            180 => [self.w - x, self.h - y],
            270 => [self.h - y, x],
            _ => [x, y],
        };
        [v[0] * MM_PER_PT, v[1] * MM_PER_PT]
    }

    /// The sheet's size as viewed, points.
    pub(crate) fn size_pt(&self) -> (f64, f64) {
        if self.rotate % 180 == 90 { (self.h, self.w) } else { (self.w, self.h) }
    }

    /// The matrix (`cm`) taking points on the sheet as viewed (origin lower left, y up) to the
    /// page's own space: the inverse of [`Sheet::view`] without the millimetres.
    pub(crate) fn viewed_to_page(&self) -> Matrix {
        let m = match self.rotate {
            90 => [0.0, 1.0, -1.0, 0.0, self.w, 0.0],
            180 => [-1.0, 0.0, 0.0, -1.0, self.w, self.h],
            270 => [0.0, -1.0, 1.0, 0.0, 0.0, self.h],
            _ => IDENTITY,
        };
        [m[0], m[1], m[2], m[3], m[4] + self.x0, m[5] + self.y0]
    }

    /// The sheet's size as viewed, millimetres.
    pub(crate) fn size_mm(&self) -> (f64, f64) {
        if self.rotate % 180 == 90 { (self.h * MM_PER_PT, self.w * MM_PER_PT) } else { (self.w * MM_PER_PT, self.h * MM_PER_PT) }
    }
}

fn read_page(doc: &Document, page_number: u32, id: lopdf::ObjectId, inflated: &mut usize) -> PrintPage {
    let page = doc.get_dictionary(id).ok();
    let sheet = Sheet::of(doc, page);
    let rotate = sheet.rotate;
    let resources = page.and_then(|p| inherited(doc, p, b"Resources")).and_then(|o| dict_of(doc, o));
    let mut reader = PageReader { doc, glyphs: Vec::new(), images: 0, pictures: Vec::new(), operations: 0, skipped: Vec::new(), inflated: *inflated };
    match doc.get_page_content_with_limit(id, MAX_STREAM_BYTES) {
        Ok(content) => {
            reader.inflated = reader.inflated.saturating_add(content.len());
            reader.run(&content, resources, IDENTITY, 0);
        }
        Err(e) => reader.skip(format!("the page's content would not open: {e}")),
    }
    *inflated = reader.inflated;
    let view = |p: [f64; 2]| sheet.view(p);
    let glyphs: Vec<Glyph> = reader
        .glyphs
        .iter()
        .map(|g| {
            let up_end = view([g.start[0] + g.up[0], g.start[1] + g.up[1]]);
            let start = view(g.start);
            Glyph { text: g.text.clone(), start, end: view(g.end), up: [up_end[0] - start[0], up_end[1] - start[1]] }
        })
        .collect();
    let (width_mm, height_mm) = sheet.size_mm();
    PrintPage { number: page_number, width_mm, height_mm, rotate, spans: spans_of(&glyphs), images: reader.images, skipped: reader.skipped }
}

/// A scan page's picture, as [`page_picture`] takes it out of the print.
#[derive(Clone, Debug, Serialize)]
pub struct PagePicture {
    /// The page's number, from 1.
    pub page: u32,
    /// The picture's number on its page, from 1, biggest on the sheet first.
    pub picture: u32,
    /// `"jpg"` (the stored JPEG, passed through) or `"png"` (decoded and written again).
    pub format: &'static str,
    #[serde(skip)]
    pub bytes: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
    /// Pixel to sheet: a pixel's `[x, y]` from the picture's top-left corner (y down) goes to
    /// millimetres from the sheet's lower-left corner as viewed by `[a b c d e f]`:
    /// `x' = a x + c y + e`, `y' = b x + d y + f`.
    pub to_sheet_mm: [f64; 6],
    /// The sheet's size as viewed, millimetres.
    pub width_mm: f64,
    pub height_mm: f64,
    /// Rows the stored picture stopped short of (a cut-short fax scan), left white: the bottom of
    /// the picture is missing, not blank.
    pub short_rows: u32,
}

/// The most pictures written from one page; a page with more is refused by name.
const MAX_PAGE_PICTURES: usize = 16;

/// Every picture a page draws, biggest on the sheet first, for reading a scan: the stored JPEG as
/// it is, other pictures decoded and written as PNG (Flate or no filter, gray or RGB at 1 or 8
/// bits; CCITT Group 4 fax), each with where its pixels sit on the sheet and the rows a cut-short
/// fax stopped short of. A page that draws no picture, more than [`MAX_PAGE_PICTURES`], or one in
/// a form this does not read (JBIG2, JPEG 2000, Group 3 fax, a negative or CMYK JPEG) is an error
/// that names the page and the picture: a page is never read in part.
///
/// Hostile input, guarded as [`read_print_text`] is.
pub fn page_pictures(bytes: &[u8], page: u32) -> Result<Vec<PagePicture>> {
    let unreadable = || IoError::Invalid("this PDF could not be read".to_owned());
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("print-picture".to_owned())
            .stack_size(READ_STACK_BYTES)
            .spawn_scoped(scope, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pictures_unguarded(bytes, page))));
        match worker {
            Ok(handle) => match handle.join() {
                Ok(Ok(read)) => read,
                _ => Err(unreadable()),
            },
            Err(e) => Err(IoError::Invalid(format!("this PDF could not be read: {e}"))),
        }
    })
}

fn pictures_unguarded(bytes: &[u8], page_number: u32) -> Result<Vec<PagePicture>> {
    let options = LoadOptions::with_max_decompressed_size(MAX_STREAM_BYTES);
    let doc = Document::load_mem_with_options(bytes, options).map_err(|e| IoError::Invalid(format!("this PDF could not be read: {e}")))?;
    let Some(&id) = doc.get_pages().get(&page_number) else {
        return Err(IoError::Invalid(format!("the print has no page {page_number}")));
    };
    let page = doc.get_dictionary(id).ok();
    let sheet = Sheet::of(&doc, page);
    let resources = page.and_then(|p| inherited(&doc, p, b"Resources")).and_then(|o| dict_of(&doc, o));
    let mut reader = PageReader { doc: &doc, glyphs: Vec::new(), images: 0, pictures: Vec::new(), operations: 0, skipped: Vec::new(), inflated: 0 };
    let content = doc
        .get_page_content_with_limit(id, MAX_STREAM_BYTES)
        .map_err(|e| IoError::Invalid(format!("page {page_number}'s content would not open: {e}")))?;
    reader.run(&content, resources, IDENTITY, 0);
    if reader.images == 0 {
        return Err(IoError::Invalid(format!("page {page_number} draws no picture")));
    }
    if reader.images > reader.pictures.len() {
        return Err(IoError::Invalid(format!(
            "page {page_number} draws a picture this does not read (one inside its content, or past the first {MAX_PICTURES})"
        )));
    }
    if reader.pictures.len() > MAX_PAGE_PICTURES {
        return Err(IoError::Invalid(format!("page {page_number} draws {} pictures, more than the {MAX_PAGE_PICTURES} read", reader.pictures.len())));
    }
    let area = |m: &Matrix| (m[0] * m[3] - m[1] * m[2]).abs();
    let mut placed = reader.pictures.clone();
    placed.sort_by(|a, b| area(&b.0).total_cmp(&area(&a.0)));
    let (width_mm, height_mm) = sheet.size_mm();
    let mut out = Vec::new();
    let mut pixels = 0u64;
    for (k, (at_matrix, picture_id)) in placed.into_iter().enumerate() {
        let name = format!("page {page_number}'s picture {}", k + 1);
        let Ok(Object::Stream(stream)) = doc.get_object(picture_id) else {
            return Err(IoError::Invalid(format!("{name} could not be read")));
        };
        let decoded = crate::print_picture::decode(&doc, stream).map_err(|e| IoError::Invalid(format!("{name}: {e}")))?;
        pixels = pixels.saturating_add(u64::from(decoded.width) * u64::from(decoded.height));
        if pixels > crate::print_picture::MAX_PIXELS {
            return Err(IoError::Invalid(format!(
                "page {page_number}'s pictures pass {} million pixels together",
                crate::print_picture::MAX_PIXELS / 1_000_000
            )));
        }
        // Image space is the unit square, its first row at the top: pixel (x, y) is at (x/W, 1 - y/H),
        // then through the full placement, the page's box origin and its turn.
        let (wp, hp) = (f64::from(decoded.width), f64::from(decoded.height));
        let at = |x: f64, y: f64| sheet.view(apply(&at_matrix, [x / wp, 1.0 - y / hp]));
        let (o, ex, ey) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
        out.push(PagePicture {
            page: page_number,
            picture: k as u32 + 1,
            format: decoded.format,
            bytes: decoded.bytes,
            width_px: decoded.width,
            height_px: decoded.height,
            to_sheet_mm: [ex[0] - o[0], ex[1] - o[1], ey[0] - o[0], ey[1] - o[1], o[0], o[1]],
            width_mm,
            height_mm,
            short_rows: decoded.short_rows,
        });
    }
    Ok(out)
}

/// A sheet vector's length, through the kernel.
fn length(v: [f64; 2]) -> f64 {
    let v3 = [v[0], v[1], 0.0];
    solidcraft_kernel::affine::unit_axis_direction(v3, 0.0).map_or(0.0, |unit| solidcraft_kernel::affine::distance_along([0.0; 3], unit, v3).abs())
}

/// A span from its text and its baseline's two ends, reading along unit `dir`, of em `size`, all on
/// the sheet in millimetres; its box runs a descent below the baseline and an ascent above.
pub(crate) fn baseline_span(text: &str, start: [f64; 2], end: [f64; 2], dir: [f64; 2], size: f64) -> Option<TextSpan> {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return None;
    }
    let normal = [-dir[1], dir[0]];
    let below = [normal[0] * -DESCENT_EMS * size, normal[1] * -DESCENT_EMS * size];
    let above = [normal[0] * ASCENT_EMS * size, normal[1] * ASCENT_EMS * size];
    let corner = |p: [f64; 2], off: [f64; 2]| [p[0] + off[0], p[1] + off[1]];
    Some(TextSpan {
        text,
        at: start,
        angle: solidcraft_kernel::affine::signed_unit_angle([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [dir[0], dir[1], 0.0]).unwrap_or(0.0).to_degrees(),
        size,
        length: length([end[0] - start[0], end[1] - start[1]]),
        corners: [corner(start, below), corner(end, below), corner(end, above), corner(start, above)],
        group: None,
    })
}

/// A sheet vector's length, through the kernel, for the scan reader.
pub(crate) fn sheet_length(v: [f64; 2]) -> f64 {
    length(v)
}

/// Join glyphs that follow on along one baseline into spans.
fn spans_of(glyphs: &[Glyph]) -> Vec<TextSpan> {
    struct Open {
        text: String,
        start: [f64; 2],
        end: [f64; 2],
        dir: [f64; 2],
        size: f64,
        up: [f64; 2],
    }
    fn close(open: Open) -> Option<TextSpan> {
        let _ = open.up;
        baseline_span(&open.text, open.start, open.end, open.dir, open.size)
    }
    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    for g in glyphs {
        let size = length(g.up);
        if !(size > 1e-6) {
            continue;
        }
        let along = [g.end[0] - g.start[0], g.end[1] - g.start[1]];
        // A glyph's reading direction: along its advance, else square to its up vector.
        let dir = if length(along) > 1e-9 { [along[0] / length(along), along[1] / length(along)] } else { [g.up[1] / size, -g.up[0] / size] };
        if let Some(o) = open.as_mut() {
            let same_dir = cad_geom::det::acos((o.dir[0] * dir[0] + o.dir[1] * dir[1]).clamp(-1.0, 1.0)).to_degrees() <= SAME_DIRECTION_DEG;
            let same_size = (size - o.size).abs() <= SAME_SIZE_SHARE * o.size.max(size);
            let gap = [g.start[0] - o.end[0], g.start[1] - o.end[1]];
            let ahead = gap[0] * o.dir[0] + gap[1] * o.dir[1];
            let off = (gap[1] * o.dir[0] - gap[0] * o.dir[1]).abs();
            if same_dir && same_size && off <= OFF_LINE_EMS * o.size && ahead > -0.3 * o.size && ahead < SPAN_BREAK_EMS * o.size {
                if ahead >= SPACE_EMS * o.size && !o.text.ends_with(' ') && !g.text.starts_with(' ') {
                    o.text.push(' ');
                }
                o.text.push_str(&g.text);
                o.end = g.end;
                continue;
            }
        }
        if let Some(done) = open.take().and_then(close) {
            out.push(done);
        }
        open = Some(Open { text: g.text.clone(), start: g.start, end: g.end, dir, size, up: g.up });
    }
    if let Some(done) = open.take().and_then(close) {
        out.push(done);
    }
    out
}

#[cfg(test)]
#[path = "print_read_tests.rs"]
mod tests;
