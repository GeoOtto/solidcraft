//! The print itself beside the Print Callouts list (George, 2026-12-21: "show the pdf with the
//! tags and a linked list", "highlight a dim and it shows in the list"): the page the rows were
//! read off, drawn as a picture, with a numbered tag beside each row's callout (its F number,
//! coloured by where it stands). A tag under the pointer lights its row in the list; a tag
//! clicked scrolls the list to its row; a row under the pointer in the list lights its tag.
//!
//! The page is drawn on a worker thread (a print on a share can be slow to read), from the PDF
//! the list was read from: one with other bytes is refused, so a tag never lands on another print.

use std::sync::mpsc::Receiver;

use serde_json::Value;
use solidcraft_theme::Tokens;

use crate::{SolveApp, ui_kit};
use solidcraft_engine::panels::Zone;

/// The longest side a page is drawn at, pixels: sharp enough to read a callout at twice the size
/// the view first shows it.
const SIDE_PX: u32 = 2400;
/// The largest print read, bytes (as `print.read`).
const MAX_PRINT_BYTES: u64 = 256 << 20;
/// A tag's radius on screen, points.
const TAG_RADIUS: f32 = 8.0;
/// Room between a tag and its callout, points.
const TAG_GAP: f32 = 2.0;
/// How wide the print first shows, points.
const VIEW_WIDTH: f32 = 720.0;
/// How soon a page is asked for again while other drawings run, seconds.
const ASK_AGAIN_S: f64 = 0.25;
/// How long a page waits for other drawings before the view says so, seconds: longer than a
/// drawing is given ([`solidcraft_engine::io::print_render::DRAW_SECONDS`]).
const LONGEST_WAIT_S: f64 = 30.0;
/// The most memory the drawn pages kept for going back to them may take, bytes (about eight
/// pages at [`SIDE_PX`]).
const KEPT_BYTES: usize = 128 << 20;

/// Why a page could not be drawn, said in the window's language once it is back on the window
/// thread.
enum Fail {
    Read(String),
    TooBig,
    NoFingerprint,
    OtherPdf,
    Draw(String),
    /// Every place for a drawing is taken (pages turned quickly): asked again shortly.
    Busy,
}

type Drawn = Result<solidcraft_engine::io::print_render::PagePicture, Fail>;

/// The open view: which print and page, and the page's picture (or the worker drawing it).
struct View {
    document: String,
    plane: u64,
    page: u32,
    pdf: String,
    sha: String,
    picture: Option<Result<egui::TextureHandle, String>>,
    drawing: Option<Receiver<Drawn>>,
    /// While other drawings run: since when this page waits, and when it is asked for again.
    waiting: Option<(f64, f64)>,
    /// Shown as large as the space over the model takes, to read a big sheet.
    large: bool,
    /// Where the page was drawn last frame, on screen.
    shown: Option<egui::Rect>,
}

/// A page already drawn, kept by the print's fingerprint and the page so going back to it while
/// the view is open never draws it twice. Closing the view lets every kept page go, so the next
/// opening reads the file again and a print changed on disk is refused, not shown from memory.
struct Kept {
    sha: String,
    page: u32,
    texture: egui::TextureHandle,
    bytes: usize,
}

thread_local! {
    static VIEW: std::cell::RefCell<Option<View>> = const { std::cell::RefCell::new(None) };
    static KEPT: std::cell::RefCell<Vec<Kept>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The page drawn before, newest kept last.
fn kept(sha: &str, page: u32) -> Option<egui::TextureHandle> {
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        let at = k.iter().position(|d| d.sha == sha && d.page == page)?;
        let d = k.remove(at);
        let texture = d.texture.clone();
        k.push(d);
        Some(texture)
    })
}

/// Keep a drawn page, the oldest let go while the kept pages take more than [`KEPT_BYTES`].
fn keep(sha: &str, page: u32, texture: &egui::TextureHandle, bytes: usize) {
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        k.retain(|d| !(d.sha == sha && d.page == page));
        k.push(Kept { sha: sha.to_owned(), page, texture: texture.clone(), bytes });
        while k.len() > 1 && k.iter().map(|d| d.bytes).sum::<usize>() > KEPT_BYTES {
            k.remove(0);
        }
    })
}

/// How many pages are kept and the memory they take (for the tests).
#[cfg(test)]
pub(crate) fn kept_pages() -> (usize, usize) {
    KEPT.with(|k| (k.borrow().len(), k.borrow().iter().map(|d| d.bytes).sum()))
}

/// What the view did this frame: the row whose tag is under the pointer, and a row whose tag
/// was clicked (as `(plane, number)`).
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Linked {
    pub hovered: Option<(u64, u64)>,
    pub clicked: Option<(u64, u64)>,
}

/// Show the print on `plane` from `pdf` (its fingerprint `sha`), on `page`.
pub(crate) fn open_view(app: &SolveApp, plane: u64, pdf: String, sha: String, page: u32) {
    // Another print opened in its place reads its file afresh too.
    KEPT.with(|k| k.borrow_mut().clear());
    let view = View {
        document: app.session.document_id.clone(),
        plane,
        page,
        pdf,
        sha,
        picture: None,
        drawing: None,
        waiting: None,
        large: false,
        shown: None,
    };
    VIEW.with(|v| *v.borrow_mut() = Some(view));
}

pub(crate) fn close_view() {
    VIEW.with(|v| *v.borrow_mut() = None);
    KEPT.with(|k| k.borrow_mut().clear());
}

/// The print the view shows, if it is open on this design.
pub(crate) fn viewing(app: &SolveApp) -> Option<u64> {
    VIEW.with(|v| v.borrow().as_ref().filter(|k| k.document == app.session.document_id).map(|k| k.plane))
}

/// Draw the view when it is open on this design; `lit` is the row lit in the list (its tag is
/// drawn lit), `prints` is `print.rows`' answer.
pub(crate) fn show(app: &SolveApp, ctx: &egui::Context, prints: &[Value], lit: Option<(u64, u64)>) -> Linked {
    let Some(mut view) = VIEW.with(|v| v.borrow_mut().take()) else { return Linked::default() };
    if view.document != app.session.document_id {
        VIEW.with(|v| *v.borrow_mut() = Some(view));
        return Linked::default();
    }
    let Some(print) = prints.iter().find(|p| p["plane"].as_u64() == Some(view.plane)) else {
        // The print came off the model: the view goes with it.
        return Linked::default();
    };
    draw_page(ctx, &mut view);
    let rows: Vec<&Value> = print["rows"].as_array().map(|r| r.iter().collect()).unwrap_or_default();
    let mut pages: Vec<u32> = rows.iter().filter_map(|r| r["page"].as_u64().and_then(|p| u32::try_from(p).ok())).collect();
    pages.sort_unstable();
    pages.dedup();
    let title = print["name"].as_str().unwrap_or_default();
    let mut linked = Linked::default();
    let mut go_to: Option<u32> = None;
    let page = view.page;
    // Over the model, clear of the docked panels: the list stays in sight beside it.
    let mut large = view.large;
    let room = room(app, app.viewport.rect.unwrap_or_else(|| ctx.content_rect()), large);
    let width = if large { large_width(room.size(), view.shown) } else { VIEW_WIDTH.min(room.width() - 32.0).max(320.0) };
    // Each size keeps the place it was moved to.
    let (closed, action) = ui_kit::Window::new(egui::Id::unique(("sc_print_view", large)), "measure", title)
        .placed(egui::Align2::RIGHT_TOP, room.right_top() + egui::vec2(-16.0, 16.0))
        .actions("", tr!("ui.close"), None)
        .cards(width / Tokens::get().form_card_width)
        .show(ctx, true, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (label, tip) = if large {
                    (tr!("ui.print_view.smaller"), tr!("ui.print_view.smaller_tip"))
                } else {
                    (tr!("ui.print_view.larger"), tr!("ui.print_view.larger_tip"))
                };
                if ui_kit::icon_label_button(ui, label, "zoom", true, false).on_hover_text(tip).clicked() {
                    large = !large;
                }
                for p in pages.iter().filter(|_| pages.len() > 1) {
                    ui.push_id(("print_view_page", *p), |ui| {
                        let label = tr!("ui.print_view.page", page = &p.to_string());
                        if ui_kit::button(ui, label, ui_kit::Button::Enabled(*p != page)).clicked() {
                            go_to = Some(*p);
                        }
                    });
                }
            });
            ui_kit::text(ui, tr!("ui.print_view.key"), ui_kit::Text::Note("print_view_key"));
            match &view.picture {
                None => {
                    ui_kit::text(ui, tr!("ui.print_view.drawing"), ui_kit::Text::Note("print_view_drawing"));
                }
                Some(Err(why)) => {
                    ui_kit::text(ui, why, ui_kit::Text::Error("print_view_error"));
                }
                Some(Ok(texture)) => {
                    let (on_page, shown) = page_with_tags(ui, texture, view.plane, page, &rows, lit);
                    linked = on_page;
                    view.shown = Some(shown);
                }
            }
        });
    if let Some(p) = go_to {
        view.page = p;
        view.picture = None;
        view.drawing = None;
        view.waiting = None;
    }
    view.large = large;
    if closed || action == ui_kit::Action::Cancel {
        KEPT.with(|k| k.borrow_mut().clear());
    } else {
        VIEW.with(|v| *v.borrow_mut() = Some(view));
    }
    if view_busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    linked
}

fn view_busy() -> bool {
    VIEW.with(|v| v.borrow().as_ref().is_some_and(|k| k.drawing.is_some() || k.waiting.is_some()))
}

/// Where the print goes: left of the panels docked on the right, so the list it is linked with is
/// never under it, and below the ribbon. `large` also takes the space over the ribbon and over the
/// panels on the left.
fn room(app: &SolveApp, viewport: egui::Rect, large: bool) -> egui::Rect {
    let mut room = crate::shell::content_rect(app, viewport);
    let docked = app.universal_panel_frame().map(|frame| frame.layout.sections.clone()).unwrap_or_default();
    let sides = || docked.iter().map(|s| (s.zone, crate::panel_runtime::egui_rect(s.outer)));
    if let Some(left) = sides().filter(|(zone, _)| *zone == Zone::Right).map(|(_, r)| r.left()).reduce(f32::min) {
        room.max.x = left.max(room.left() + 352.0);
    }
    if !large && let Some(top) = sides().filter(|(zone, _)| *zone == Zone::Left).map(|(_, r)| r.top()).reduce(f32::min) {
        room.min.y = top.clamp(room.top(), room.center().y);
    }
    room
}

/// The width that shows the whole page as large as `room` (the space over the model) takes; the
/// page's shape is what was `shown` last frame.
fn large_width(room: egui::Vec2, shown: Option<egui::Rect>) -> f32 {
    // Around the page: the window's own edges, and its title, buttons, note and footer.
    let (across, down) = (room.x - 32.0, room.y - 200.0);
    let shape = shown.map_or(1.5, |r| r.width() / r.height().max(1.0));
    across.min(down * shape + 32.0).max(VIEW_WIDTH.min(across)).max(320.0)
}

/// Start the page's drawing on a worker, or take its picture once drawn.
fn draw_page(ctx: &egui::Context, view: &mut View) {
    if view.picture.is_some() {
        return;
    }
    if view.drawing.is_none()
        && let Some(texture) = kept(&view.sha, view.page)
    {
        view.picture = Some(Ok(texture));
        return;
    }
    if let Some(rx) = &view.drawing {
        match rx.try_recv() {
            Ok(drawn) => {
                view.drawing = None;
                let now = ctx.input(|i| i.time);
                if matches!(drawn, Err(Fail::Busy)) {
                    let since = view.waiting.map_or(now, |(since, _)| since);
                    if now - since < LONGEST_WAIT_S {
                        view.waiting = Some((since, now + ASK_AGAIN_S));
                        return;
                    }
                }
                view.waiting = None;
                view.picture = Some(match drawn {
                    Ok(p) => {
                        let image = egui::ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.rgba);
                        let texture = ctx.load_texture(format!("print_view:{}:{}", view.sha, view.page), image, egui::TextureOptions::LINEAR);
                        keep(&view.sha, view.page, &texture, p.rgba.len());
                        Ok(texture)
                    }
                    Err(fail) => Err(said(fail)),
                });
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                view.drawing = None;
                view.picture = Some(Err(tr!("ui.print_view.not_drawn", why = "").to_string()));
            }
        }
        return;
    }
    if view.waiting.is_some_and(|(_, again)| ctx.input(|i| i.time) < again) {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (pdf, sha, page) = (view.pdf.clone(), view.sha.clone(), view.page);
    // Never a picture bigger than the graphics card takes: egui panics on one that is.
    let side = SIDE_PX.min(u32::try_from(ctx.input(|i| i.max_texture_side)).unwrap_or(SIDE_PX));
    let started = std::thread::Builder::new().name("print-view".to_owned()).spawn(move || {
        let _ = tx.send(read_and_draw(&pdf, &sha, page, side));
    });
    match started {
        Ok(_) => view.drawing = Some(rx),
        Err(e) => view.picture = Some(Err(tr!("ui.print_view.not_drawn", why = &e.to_string()).to_string())),
    }
}

/// The print's bytes, checked against the fingerprint the list was read with, and its page drawn.
fn read_and_draw(path: &str, sha: &str, page: u32, side: u32) -> Drawn {
    use sha2::{Digest, Sha256};
    use solidcraft_engine::io::print_render;
    use std::io::Read;
    // Asked before the file is read: a print on a share is not read again for every ask.
    if print_render::all_busy() {
        return Err(Fail::Busy);
    }
    if sha.is_empty() {
        return Err(Fail::NoFingerprint);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_PRINT_BYTES + 1).read_to_end(&mut bytes)).map_err(|e| Fail::Read(e.to_string()))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PRINT_BYTES {
        return Err(Fail::TooBig);
    }
    let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if got != sha {
        return Err(Fail::OtherPdf);
    }
    print_render::render_page_when_free(&bytes, page, side).map_err(|e| Fail::Draw(e.to_string()))?.ok_or(Fail::Busy)
}

fn said(fail: Fail) -> String {
    match fail {
        Fail::Read(why) | Fail::Draw(why) => tr!("ui.print_view.not_drawn", why = &why).to_string(),
        Fail::TooBig => tr!("ui.print_rows.too_big", size = &(MAX_PRINT_BYTES >> 20).to_string()).to_string(),
        Fail::NoFingerprint => tr!("ui.print_rows.no_fingerprint").to_string(),
        Fail::OtherPdf => tr!("ui.print_rows.other_pdf").to_string(),
        Fail::Busy => tr!("ui.print_view.busy").to_string(),
    }
}

/// Where a row stands, as its tag's colour.
pub(crate) fn tag_colour(row: &Value) -> egui::Color32 {
    let t = Tokens::get();
    match row["state"].as_str() {
        Some("accepted") => t.agent_ok,
        Some("left_off") => t.text_dim,
        Some("waiting") if row["status"].as_str().is_some_and(|s| s != "unmatched") => t.warning,
        _ => t.error,
    }
}

/// A row's tag centre and its callout's box, on a page drawn in `image`.
pub(crate) fn tag_place(image: egui::Rect, area: [f32; 4]) -> (egui::Pos2, egui::Rect) {
    let at = |x: f32, y: f32| egui::pos2(image.left() + x * image.width(), image.top() + y * image.height());
    let callout = egui::Rect::from_min_max(at(area[0], area[1]), at(area[2], area[3]));
    let left = callout.left() - TAG_GAP - TAG_RADIUS;
    let x = if left - TAG_RADIUS >= image.left() { left } else { callout.right() + TAG_GAP + TAG_RADIUS };
    (egui::pos2(x, callout.center().y), callout)
}

/// The page, its tags on it, and which tag the pointer is on or clicked.
fn page_with_tags(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    plane: u64,
    page: u32,
    rows: &[&Value],
    lit: Option<(u64, u64)>,
) -> (Linked, egui::Rect) {
    let t = Tokens::get();
    let size = texture.size_vec2();
    let width = ui.available_width().max(160.0);
    let shown = egui::vec2(width, width * size.y / size.x.max(1.0));
    let response = ui.add(egui::Image::new(texture).fit_to_exact_size(shown).sense(egui::Sense::click()));
    let image = response.rect;
    let painter = ui.painter_at(image.expand(TAG_RADIUS * 2.0));
    let pointer = response.hover_pos();
    let mut linked = Linked::default();
    let mut placed: Vec<(u64, egui::Pos2, egui::Rect, egui::Color32)> = Vec::new();
    for row in rows {
        let (Some(number), Some(row_page)) = (row["number"].as_u64(), row["page"].as_u64()) else { continue };
        if row_page != u64::from(page) {
            continue;
        }
        let area: Vec<f32> = row["area"].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
        let [x0, y0, x1, y1] = area[..] else { continue };
        let (mut centre, callout) = tag_place(image, [x0, y0, x1, y1]);
        // Step down past a tag already on the spot, as the tagged copy does.
        for _ in 0..8 {
            if !placed.iter().any(|(_, c, ..)| (c.x - centre.x).abs() < 2.0 * TAG_RADIUS && (c.y - centre.y).abs() < 2.0 * TAG_RADIUS) {
                break;
            }
            centre.y += 2.0 * TAG_RADIUS + 1.0;
        }
        placed.push((number, centre, callout, tag_colour(row)));
    }
    for (number, centre, callout, colour) in &placed {
        let on = pointer.is_some_and(|p| p.distance(*centre) <= TAG_RADIUS || callout.contains(p));
        if on {
            linked.hovered = Some((plane, *number));
            if response.clicked() {
                linked.clicked = Some((plane, *number));
            }
        }
        let shine = on || lit == Some((plane, *number));
        if shine {
            painter.rect_stroke(callout.expand(2.0), 2.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Outside);
        }
        let fill = if shine { *colour } else { t.paper_white };
        let ink = if shine { t.paper_white } else { t.paper_ink };
        painter.circle(*centre, TAG_RADIUS, fill, egui::Stroke::new(if shine { 2.5 } else { 1.5 }, *colour));
        painter.text(*centre, egui::Align2::CENTER_CENTER, number.to_string(), egui::FontId::proportional(TAG_RADIUS * 1.1), ink);
    }
    if linked.hovered.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (linked, image)
}

/// Where the page shows and whether its picture is drawn (for the tests).
#[cfg(test)]
pub(crate) fn shown() -> Option<(egui::Rect, bool)> {
    VIEW.with(|v| v.borrow().as_ref().and_then(|k| Some((k.shown?, matches!(k.picture, Some(Ok(_)))))))
}

/// The view's error, if the page could not be drawn (for the tests).
#[cfg(test)]
pub(crate) fn error() -> Option<String> {
    VIEW.with(|v| v.borrow().as_ref().and_then(|k| k.picture.as_ref().and_then(|p| p.as_ref().err().cloned())))
}
