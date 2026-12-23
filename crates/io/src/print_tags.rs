//! A tagged copy of a customer's print: a numbered tag beside each callout the print list read,
//! the number being the list's feature number, so tag 15 on the sheet is F15 in the list.
//!
//! The print itself is never changed: the tags are drawn into a new PDF the caller writes to a
//! new file. The page's own drawing is wrapped in `q`/`Q` so nothing it leaves set reaches the
//! tags, and the tags are drawn on the sheet as it is viewed (the page's `Rotate` applied), so
//! they stand upright whichever way the page is turned.

use lopdf::{Dictionary, Document, LoadOptions, Object, Stream};

use crate::print_read::{MAX_STREAM_BYTES, Matrix, READ_STACK_BYTES, Sheet, deref, dict_of, inherited};
use crate::{IoError, Result};

/// Most tags one copy carries; a list longer than this is not a print list.
pub const MAX_TAGS: usize = 2_000;
/// Most pages a copy is tagged on (the reader reads no more).
const MAX_PAGES: usize = 200;
/// A tag's radius, points on the sheet (a 17 x 11 sheet's tag is about 0.2 in across).
const RADIUS_PT: f64 = 7.0;
/// Room between a tag and its callout's box, points.
const GAP_PT: f64 = 2.0;
/// The tag's number height, points.
const NUMBER_PT: f64 = 7.5;
/// Helvetica Bold's digit width, ems.
const DIGIT_EMS: f64 = 0.556;
/// A circle's control-point share for four Bezier quarters.
const KAPPA: f64 = 0.552_284_75;
/// The font's resource name on a tagged page.
const FONT_NAME: &str = "TagFontF1";
/// The line along the top of each tagged page.
const HEADER: &str = "TAGGED COPY - NOT THE APPROVED PRINT. TAG NUMBERS ARE THE FEATURE LIST'S F NUMBERS.";

/// Where a feature stands, which picks its tag's colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagStatus {
    /// A person OK'd it: green.
    Accepted,
    /// Found on the model, waiting for a person's OK: orange.
    Waiting,
    /// Not found on the model (no size, or nothing fits): red.
    NotFound,
    /// Left off the list by a person: grey.
    LeftOut,
}

impl TagStatus {
    fn colour(self) -> [f64; 3] {
        match self {
            TagStatus::Accepted => [0.08, 0.55, 0.18],
            TagStatus::Waiting => [0.93, 0.50, 0.02],
            TagStatus::NotFound => [0.82, 0.08, 0.08],
            TagStatus::LeftOut => [0.50, 0.50, 0.50],
        }
    }
}

/// One tag: the feature's number, its page, and its box as shares of the sheet as viewed
/// (`[left, top, right, bottom]`, from the top left), as the feature list gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tag {
    pub number: u32,
    pub page: u32,
    pub area: [f64; 4],
    pub status: TagStatus,
}

/// What [`tag_print`] made.
#[derive(Debug, Clone, PartialEq)]
pub struct TaggedPrint {
    /// The tagged copy, a whole PDF.
    pub pdf: Vec<u8>,
    /// How many tags were drawn.
    pub drawn: usize,
    /// Why a tag was not drawn, one line each.
    pub skipped: Vec<String>,
}

/// Draw `tags` onto a copy of the print `bytes`.
///
/// A customer's print is hostile input: the PDF library runs on its own thread with a large
/// stack, and a panic in it becomes an error, never a crash.
pub fn tag_print(bytes: &[u8], tags: &[Tag]) -> Result<TaggedPrint> {
    if tags.len() > MAX_TAGS {
        return Err(IoError::Invalid(format!("{} tags is more than a print list holds ({MAX_TAGS})", tags.len())));
    }
    let unreadable = || IoError::Invalid("this PDF could not be tagged".to_owned());
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("print-tags".to_owned())
            .stack_size(READ_STACK_BYTES)
            .spawn_scoped(scope, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tag_unguarded(bytes, tags))));
        match worker {
            Ok(handle) => match handle.join() {
                Ok(Ok(tagged)) => tagged,
                _ => Err(unreadable()),
            },
            Err(e) => Err(IoError::Invalid(format!("this PDF could not be tagged: {e}"))),
        }
    })
}

fn tag_unguarded(bytes: &[u8], tags: &[Tag]) -> Result<TaggedPrint> {
    let options = LoadOptions::with_max_decompressed_size(MAX_STREAM_BYTES);
    let mut doc = Document::load_mem_with_options(bytes, options).map_err(|e| IoError::Invalid(format!("this PDF could not be read: {e}")))?;
    if doc.is_encrypted() {
        return Err(IoError::Invalid("this PDF is locked with a password, so it cannot be tagged".to_owned()));
    }
    let pages = doc.get_pages();
    let mut skipped = Vec::new();
    let mut drawn = 0usize;
    let mut font: Option<lopdf::ObjectId> = None;
    let mut wanted: Vec<u32> = tags.iter().map(|t| t.page).collect();
    wanted.sort_unstable();
    wanted.dedup();
    for (k, page_number) in wanted.iter().enumerate() {
        let on_page: Vec<&Tag> = tags.iter().filter(|t| t.page == *page_number).collect();
        let Some(&id) = pages.get(page_number).filter(|_| k < MAX_PAGES) else {
            for t in &on_page {
                skipped.push(format!("F{}: the print has no page {}", t.number, t.page));
            }
            continue;
        };
        let (stream, count) = {
            let page = doc.get_dictionary(id).ok();
            let sheet = Sheet::of(&doc, page);
            draw_page(&sheet, &on_page, &mut skipped)
        };
        let font_id = *font.get_or_insert_with(|| doc.add_object(font_dictionary()));
        add_to_page(&mut doc, id, font_id, stream)?;
        drawn += count;
    }
    let mut pdf = Vec::new();
    doc.save_to(&mut pdf).map_err(|e| IoError::Invalid(format!("the tagged copy could not be written: {e}")))?;
    Ok(TaggedPrint { pdf, drawn, skipped })
}

fn font_dictionary() -> Dictionary {
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"Helvetica-Bold".to_vec()));
    font.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    font
}

/// Wrap the page's drawing in `q`/`Q`, add the tags after it, and give the page the tags' font.
fn add_to_page(doc: &mut Document, id: lopdf::ObjectId, font_id: lopdf::ObjectId, tags: Vec<u8>) -> Result<()> {
    let (contents, mut resources) = {
        let page = doc.get_dictionary(id).map_err(|e| IoError::Invalid(format!("a page could not be read: {e}")))?;
        let contents: Vec<Object> = match page.get(b"Contents").ok() {
            Some(Object::Array(parts)) => parts.clone(),
            Some(other @ Object::Reference(_)) => match deref(doc, other) {
                Some(Object::Array(parts)) => parts.clone(),
                _ => vec![other.clone()],
            },
            _ => Vec::new(),
        };
        let resources = inherited(doc, page, b"Resources").and_then(|o| dict_of(doc, o)).cloned().unwrap_or_default();
        (contents, resources)
    };
    let mut fonts = resources.get(b"Font").ok().and_then(|o| dict_of(doc, o)).cloned().unwrap_or_default();
    fonts.set(FONT_NAME, Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));
    let open = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let mut close = b"Q\n".to_vec();
    close.extend_from_slice(&tags);
    let close = doc.add_object(Stream::new(Dictionary::new(), close));
    let mut parts = Vec::with_capacity(contents.len() + 2);
    parts.push(Object::Reference(open));
    parts.extend(contents);
    parts.push(Object::Reference(close));
    let page = doc.get_dictionary_mut(id).map_err(|e| IoError::Invalid(format!("a page could not be changed: {e}")))?;
    page.set("Contents", Object::Array(parts));
    page.set("Resources", Object::Dictionary(resources));
    Ok(())
}

/// The drawing of one page's tags, in the page's own space, and how many were drawn.
fn draw_page(sheet: &Sheet, tags: &[&Tag], skipped: &mut Vec<String>) -> (Vec<u8>, usize) {
    let (w, h) = sheet.size_pt();
    let to_page: Matrix = sheet.viewed_to_page();
    let mut out = String::new();
    out.push_str("q\n");
    out.push_str(&format!("{} cm\n", numbers(&to_page)));
    // The header, top left.
    out.push_str(&format!("BT /{FONT_NAME} 7 Tf 0.82 0.08 0.08 rg {} {} Td ({}) Tj ET\n", pt(10.0), pt(h - 12.0), HEADER));
    let mut placed: Vec<[f64; 2]> = Vec::new();
    let mut drawn = 0usize;
    for tag in tags {
        let [left, top, right, bottom] = tag.area;
        if ![left, top, right, bottom].iter().all(|v| v.is_finite() && (-0.01..=1.01).contains(v)) || right < left || bottom < top {
            skipped.push(format!("F{}: its place on the print is not on the sheet", tag.number));
            continue;
        }
        let (x0, x1) = (left * w, right * w);
        let (y0, y1) = ((1.0 - bottom) * h, (1.0 - top) * h);
        let centre = place(x0, x1, (y0 + y1) / 2.0, w, h, &placed);
        placed.push(centre);
        out.push_str(&tag_drawing(centre, tag.number, tag.status.colour()));
        drawn += 1;
    }
    out.push_str("Q\n");
    (out.into_bytes(), drawn)
}

/// Where a tag goes: left of its callout, else right of it, kept on the sheet and stepped down
/// past tags already placed there.
fn place(x0: f64, x1: f64, y: f64, w: f64, h: f64, placed: &[[f64; 2]]) -> [f64; 2] {
    let margin = RADIUS_PT + 2.0;
    let left = x0 - GAP_PT - RADIUS_PT;
    let x = if left >= margin { left } else { (x1 + GAP_PT + RADIUS_PT).min(w - margin) };
    let mut c = [x, y.clamp(margin, (h - margin).max(margin))];
    for _ in 0..8 {
        let clash = placed.iter().any(|p| (p[0] - c[0]).abs() < 2.0 * RADIUS_PT && (p[1] - c[1]).abs() < 2.0 * RADIUS_PT);
        if !clash {
            break;
        }
        c[1] = (c[1] - 2.0 * RADIUS_PT - 1.0).max(margin);
    }
    c
}

/// A white disc ringed in `colour` with the number in it.
fn tag_drawing(c: [f64; 2], number: u32, colour: [f64; 3]) -> String {
    let r = RADIUS_PT;
    let k = KAPPA * r;
    let [x, y] = c;
    let [cr, cg, cb] = colour;
    let mut s = format!("{} {} {} RG 1 1 1 rg 1.2 w\n", pt(cr), pt(cg), pt(cb));
    s.push_str(&format!("{} {} m\n", pt(x + r), pt(y)));
    s.push_str(&format!("{} {} {} {} {} {} c\n", pt(x + r), pt(y + k), pt(x + k), pt(y + r), pt(x), pt(y + r)));
    s.push_str(&format!("{} {} {} {} {} {} c\n", pt(x - k), pt(y + r), pt(x - r), pt(y + k), pt(x - r), pt(y)));
    s.push_str(&format!("{} {} {} {} {} {} c\n", pt(x - r), pt(y - k), pt(x - k), pt(y - r), pt(x), pt(y - r)));
    s.push_str(&format!("{} {} {} {} {} {} c\n", pt(x + k), pt(y - r), pt(x + r), pt(y - k), pt(x + r), pt(y)));
    s.push_str("b\n");
    let text = number.to_string();
    let size = if text.len() > 2 { NUMBER_PT * 2.0 / text.len() as f64 } else { NUMBER_PT };
    let width = text.len() as f64 * DIGIT_EMS * size;
    s.push_str(&format!(
        "BT /{FONT_NAME} {} Tf {} {} {} rg {} {} Td ({text}) Tj ET\n",
        pt(size),
        pt(cr),
        pt(cg),
        pt(cb),
        pt(x - width / 2.0),
        pt(y - 0.36 * size)
    ));
    s
}

fn numbers(m: &Matrix) -> String {
    m.iter().map(|v| pt(*v)).collect::<Vec<_>>().join(" ")
}

/// A number as PDF writes it: three places, no exponent.
fn pt(v: f64) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".to_owned() } else { s.to_owned() }
}

/// Where a point on the sheet as viewed lands in the page's own space (for the tests).
#[cfg(test)]
pub(crate) fn viewed_to_page_point(sheet: &Sheet, p: [f64; 2]) -> [f64; 2] {
    crate::print_read::apply(&sheet.viewed_to_page(), p)
}

#[cfg(test)]
#[path = "print_tags_tests.rs"]
mod tests;
