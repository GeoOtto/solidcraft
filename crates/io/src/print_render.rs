//! A print's page drawn as a picture, for the print view beside the feature list (George,
//! 2026-12-21: "show the pdf with the tags and a linked list"). The picture is the sheet as
//! viewed (the page's `Rotate` applied), white behind, so a feature's area (shares of the viewed
//! sheet from the top left) lands on it as it does on the paper.

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use crate::print_read::READ_STACK_BYTES;
use crate::{IoError, Result};

/// The longest side a page is drawn at, pixels.
pub const MAX_SIDE_PX: u32 = 4096;
/// Most pages a print is looked through for the one asked.
const MAX_PAGES: usize = 200;

/// A page drawn: straight (not premultiplied) RGBA rows, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePicture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draw page `page` (from 1) of the print `bytes`, its longest side `side_px` pixels (at most
/// [`MAX_SIDE_PX`]).
///
/// A customer's print is hostile input: the drawing runs on its own thread with a large stack,
/// and a panic in it becomes an error, never a crash.
pub fn render_page(bytes: &[u8], page: u32, side_px: u32) -> Result<PagePicture> {
    let side = side_px.clamp(16, MAX_SIDE_PX);
    let bytes = bytes.to_vec();
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("print-render".to_owned())
            .stack_size(READ_STACK_BYTES)
            .spawn_scoped(scope, || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render_unguarded(bytes, page, side))));
        match worker {
            Ok(handle) => match handle.join() {
                Ok(Ok(picture)) => picture,
                _ => Err(IoError::Invalid("this print's page could not be drawn".to_owned())),
            },
            Err(e) => Err(IoError::Invalid(format!("this print's page could not be drawn: {e}"))),
        }
    })
}

fn render_unguarded(bytes: Vec<u8>, page: u32, side: u32) -> Result<PagePicture> {
    let pdf = Pdf::new(bytes).map_err(|e| IoError::Invalid(format!("this PDF could not be read: {e:?}")))?;
    let pages = pdf.pages();
    let index = usize::try_from(page).ok().and_then(|p| p.checked_sub(1)).filter(|p| *p < MAX_PAGES);
    let Some(page) = index.and_then(|i| pages.get(i)) else {
        return Err(IoError::Invalid(format!("the print has no page {page}")));
    };
    let (w, h) = page.render_dimensions();
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(IoError::Invalid("the page has no size".to_owned()));
    }
    let scale = side as f32 / w.max(h);
    let settings = PixmapSettings { x_scale: scale, y_scale: scale, ..Default::default() };
    let pixmap = render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &settings);
    let (width, height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    // A white sheet behind: premultiplied and straight are the same where it is opaque.
    let rgba: Vec<u8> = pixmap
        .data()
        .iter()
        .flat_map(|p| {
            let a = u16::from(p.a);
            let over = |c: u8| u8::try_from(u16::from(c) + (255 - a)).unwrap_or(u8::MAX);
            [over(p.r), over(p.g), over(p.b), 255]
        })
        .collect();
    Ok(PagePicture { width, height, rgba })
}

#[cfg(test)]
#[path = "print_render_tests.rs"]
mod tests;
