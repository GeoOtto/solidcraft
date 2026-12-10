//! A scan's text as a person or the assistant read it off its picture, turned into the same spans
//! the text layer gives (cam-plan "Plan - Reading scanned prints"), so one parser
//! ([`crate::print_callouts::callouts`]) reads both.
//!
//! The spans file is hostile input: its count, text, boxes and turns are checked against the
//! picture they name, and a file with any bad span is refused whole, never read in part.

use serde::Deserialize;

use crate::print_read::{PagePicture, PrintPage, TextSpan, baseline_span, sheet_length};
use crate::{IoError, Result};

/// The most spans one file may give.
pub const MAX_SCAN_SPANS: usize = 5_000;
/// The longest text of one span, characters.
const MAX_SPAN_CHARS: usize = 200;
/// How far past a picture's edge a box may reach, as a share of the picture's size.
const EDGE_SLACK: f64 = 0.01;

/// The spans read off a scan's pictures.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanSpans {
    pub spans: Vec<ScanSpan>,
}

/// One run of text as printed on the picture.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanSpan {
    /// The page, from 1.
    pub page: u32,
    /// The picture on the page, from 1 (biggest first, as `page_pictures` numbers them).
    #[serde(default = "first")]
    pub picture: u32,
    /// The text as printed, symbols as Unicode (Ø ± ° ⌴ ⌵ ↧).
    pub text: String,
    /// The text's box in the picture's pixels, x right and y down from its top-left corner:
    /// `[[x0, y0], [x1, y1]]`.
    pub box_px: [[f64; 2]; 2],
    /// Which way the text reads, degrees counter-clockwise as the picture is viewed (not as the
    /// sheet is): 0, 90, 180 or 270. On a picture stored on its side, upright text reading top to
    /// bottom in the pixels is 270.
    #[serde(default)]
    pub turned: i32,
    /// The callout this span belongs to, numbered by whoever reads the picture: spans with one
    /// number are read as one callout, and never joined with spans of another number or none.
    /// Give each callout its own number, a handwritten note too, so a note written beside a
    /// printed size stays its own row. Left out, spans join by nearness as on a text layer.
    #[serde(default)]
    pub callout: Option<u32>,
}

fn first() -> u32 {
    1
}

/// Read a spans file's text.
pub fn parse_scan_spans(text: &str) -> Result<ScanSpans> {
    let spans: ScanSpans = serde_json::from_str(text).map_err(|e| IoError::Invalid(format!("the scan's spans could not be read: {e}")))?;
    if spans.spans.len() > MAX_SCAN_SPANS {
        return Err(IoError::Invalid(format!("the scan gives {} spans, more than the {MAX_SCAN_SPANS} read", spans.spans.len())));
    }
    Ok(spans)
}

/// One page's spans placed on its sheet through its pictures, as a page of the print. Every span
/// must name a picture of this page and sit inside it; the first that does not refuses the page.
pub fn scan_page(page: u32, pictures: &[PagePicture], spans: &[ScanSpan]) -> Result<PrintPage> {
    let Some(sheet) = pictures.first() else {
        return Err(IoError::Invalid(format!("page {page} has no picture to place its spans on")));
    };
    let mut out = Vec::new();
    for (k, s) in spans.iter().enumerate().filter(|(_, s)| s.page == page) {
        let name = format!("span {} (page {page})", k + 1);
        let Some(pic) = pictures.iter().find(|p| p.picture == s.picture) else {
            return Err(IoError::Invalid(format!("{name} names picture {}, which the page does not have", s.picture)));
        };
        out.push(place(pic, s).map_err(|why| IoError::Invalid(format!("{name}: {why}")))?);
    }
    Ok(PrintPage {
        number: page,
        width_mm: sheet.width_mm,
        height_mm: sheet.height_mm,
        rotate: 0,
        spans: out,
        images: pictures.len(),
        skipped: Vec::new(),
    })
}

/// A span's pixels through its picture to the sheet.
fn place(pic: &PagePicture, s: &ScanSpan) -> std::result::Result<TextSpan, String> {
    let chars = s.text.chars().count();
    if s.text.trim().is_empty() || chars > MAX_SPAN_CHARS || s.text.chars().any(char::is_control) {
        return Err(format!("its text is empty, longer than {MAX_SPAN_CHARS} characters, or holds control characters"));
    }
    let [[x0, y0], [x1, y1]] = s.box_px;
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) || x1 <= x0 || y1 <= y0 {
        return Err("its box is not a box (x0 < x1 and y0 < y1, finite)".to_owned());
    }
    let (w, h) = (f64::from(pic.width_px), f64::from(pic.height_px));
    let (sx, sy) = (EDGE_SLACK * w, EDGE_SLACK * h);
    if x0 < -sx || y0 < -sy || x1 > w + sx || y1 > h + sy {
        return Err(format!("its box reaches outside the {}x{} picture", pic.width_px, pic.height_px));
    }
    // Reading direction and the glyphs' up, in pixels (y down).
    let (dir, up): ([f64; 2], [f64; 2]) = match s.turned {
        0 => ([1.0, 0.0], [0.0, -1.0]),
        90 => ([0.0, -1.0], [-1.0, 0.0]),
        180 => ([-1.0, 0.0], [0.0, 1.0]),
        270 | -90 => ([0.0, 1.0], [1.0, 0.0]),
        other => return Err(format!("turned {other} is not 0, 90, 180 or 270")),
    };
    // The box's extent along the text and across it (the em: a descent and an ascent).
    let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let dot = |p: [f64; 2], v: [f64; 2]| p[0] * v[0] + p[1] * v[1];
    let along = (x1 - x0) * dir[0].abs() + (y1 - y0) * dir[1].abs();
    let em = (x1 - x0) * up[0].abs() + (y1 - y0) * up[1].abs();
    // Where the text starts at the bottom of its box: least along the text and least up.
    let low = corners.iter().copied().min_by(|a, b| (dot(*a, dir) + dot(*a, up)).total_cmp(&(dot(*b, dir) + dot(*b, up)))).unwrap_or([x0, y1]);
    let start_px = [low[0] + up[0] * crate::print_read::DESCENT_EMS * em, low[1] + up[1] * crate::print_read::DESCENT_EMS * em];
    let end_px = [start_px[0] + dir[0] * along, start_px[1] + dir[1] * along];
    let m = pic.to_sheet_mm;
    let to_sheet = |p: [f64; 2]| [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]];
    let vector = |v: [f64; 2]| [m[0] * v[0] + m[2] * v[1], m[1] * v[0] + m[3] * v[1]];
    let (start, end) = (to_sheet(start_px), to_sheet(end_px));
    let dir_mm = vector(dir);
    let size = sheet_length(vector([up[0] * em, up[1] * em]));
    let unit = sheet_length(dir_mm);
    if !(unit > 0.0 && size > 0.0) {
        return Err("the picture's placement squashes it flat".to_owned());
    }
    let mut span = baseline_span(&s.text, start, end, [dir_mm[0] / unit, dir_mm[1] / unit], size).ok_or_else(|| "its text is empty".to_owned())?;
    span.group = s.callout;
    Ok(span)
}

#[cfg(test)]
#[path = "print_scan_tests.rs"]
mod tests;
