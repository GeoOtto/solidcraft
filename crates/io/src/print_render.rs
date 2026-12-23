//! A print's page drawn as a picture, for the print view beside the feature list (George,
//! 2026-12-21: "show the pdf with the tags and a linked list"). The picture is the sheet as
//! viewed (the page's `Rotate` applied), white behind, so a feature's area (shares of the viewed
//! sheet from the top left) lands on it as it does on the paper.
//!
//! **Display only.** The picture never feeds a model decision or a callout match: callouts come
//! from [`crate::print_read`]'s text layer. A font a print names without carrying it is drawn with
//! a stand-in (PDFium's standard 14, BSD-3-Clause), so its letters may look slightly different
//! from the paper's; nothing read from the print depends on that stand-in.
//!
//! A customer's print is hostile input: it is read whole only up to [`MAX_PRINT_BYTES`], the
//! drawing runs on its own thread with a large stack and a panic in it becomes an error, the
//! picture is at most [`MAX_SIDE_PX`] on its longest side, and a page that takes longer than
//! [`DRAW_SECONDS`] is given up (its thread finishes on its own, its answer dropped).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use crate::print_read::READ_STACK_BYTES;
use crate::{IoError, Result};

/// The longest side a page is drawn at, pixels.
pub const MAX_SIDE_PX: u32 = 4096;
/// The largest print drawn, bytes (as `print.read` reads).
pub const MAX_PRINT_BYTES: usize = 256 << 20;
/// Most pages a print may have for one of them to be drawn.
pub const MAX_PAGES: u32 = 200;
/// The longest a page's drawing may take, seconds.
pub const DRAW_SECONDS: u64 = 20;
/// Most drawings running at once. A page given up on time keeps its thread until it finishes,
/// which a hostile print may never do, so a print opened again and again cannot pile up threads.
pub const MAX_RUNNING: usize = 2;

/// Drawing threads still alive, given up on or not.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// One drawing thread counted while it lives.
#[doc(hidden)]
pub struct Running;

impl Running {
    /// Takes one of the [`MAX_RUNNING`] places until it is dropped; `None` when all are taken.
    pub fn start() -> Option<Running> {
        RUNNING.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_RUNNING).then_some(n + 1)).ok().map(|_| Running)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A page drawn: straight (not premultiplied) RGBA rows, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePicture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draw page `page` (from 1) of the print `bytes`, its longest side `side_px` pixels (at most
/// [`MAX_SIDE_PX`]). Every failure is an error saying the page could not be drawn.
pub fn render_page(bytes: &[u8], page: u32, side_px: u32) -> Result<PagePicture> {
    render_page_when_free(bytes, page, side_px)?
        .ok_or_else(|| IoError::Invalid(format!("page {page} could not be drawn: a drawing of a print is still running; try again in a moment")))
}

/// [`render_page`], with `None` when [`MAX_RUNNING`] drawings are still running: not a failure
/// of this page, so the caller can ask again.
pub fn render_page_when_free(bytes: &[u8], page: u32, side_px: u32) -> Result<Option<PagePicture>> {
    render_within(bytes, page, side_px, Duration::from_secs(DRAW_SECONDS))
}

/// Whether every place for a drawing is taken, so a caller can wait before it reads the print.
pub fn all_busy() -> bool {
    RUNNING.load(Ordering::Acquire) >= MAX_RUNNING
}

fn render_within(bytes: &[u8], page: u32, side_px: u32, limit: Duration) -> Result<Option<PagePicture>> {
    let not_drawn = |why: &str| IoError::Invalid(format!("page {page} could not be drawn: {why}"));
    if bytes.len() > MAX_PRINT_BYTES {
        return Err(not_drawn(&format!("the print is larger than {} MB", MAX_PRINT_BYTES >> 20)));
    }
    if page == 0 || page > MAX_PAGES {
        return Err(not_drawn("there is no such page"));
    }
    let side = side_px.clamp(16, MAX_SIDE_PX);
    let Some(running) = Running::start() else {
        return Ok(None);
    };
    let owned = bytes.to_vec();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::Builder::new().name("print-render".to_owned()).stack_size(READ_STACK_BYTES).spawn(move || {
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render_unguarded(owned, page, side)));
        // Its place is free before the answer is out, so the next page asked for never finds it taken.
        drop(running);
        let _ = tx.send(drawn.unwrap_or_else(|_| Err("the print broke the drawing".to_owned())));
    });
    if let Err(e) = worker {
        return Err(not_drawn(&e.to_string()));
    }
    match rx.recv_timeout(limit) {
        Ok(drawn) => drawn.map(Some).map_err(|why| not_drawn(&why)),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(not_drawn(&format!("it took longer than {} s", limit.as_secs()))),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(not_drawn("the drawing stopped")),
    }
}

fn render_unguarded(bytes: Vec<u8>, page: u32, side: u32) -> std::result::Result<PagePicture, String> {
    let pdf = Pdf::new(bytes).map_err(|e| format!("this PDF could not be read ({e:?})"))?;
    let pages = pdf.pages();
    if pages.len() > MAX_PAGES as usize {
        return Err(format!("the print has more than {MAX_PAGES} pages"));
    }
    let Some(page) = usize::try_from(page - 1).ok().and_then(|i| pages.get(i)) else {
        return Err("there is no such page".to_owned());
    };
    let (w, h) = page.render_dimensions();
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err("the page has no size".to_owned());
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
