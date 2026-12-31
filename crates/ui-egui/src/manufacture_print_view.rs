//! The print itself beside the Print Callouts list (George, 2026-12-21: "show the pdf with the
//! tags and a linked list", "highlight a dim and it shows in the list"): the page the rows were
//! read off, drawn as a picture, with a numbered tag beside each row's callout (its F number,
//! coloured by where it stands). A tag under the pointer lights its row in the list; a tag
//! clicked scrolls the list to its row; a row under the pointer in the list lights its tag, and
//! the open row's stays lit and is brought into sight.
//!
//! The window drags to any size by its corner and keeps it, the wheel zooms where the pointer is
//! and a drag moves the page (George, 2026-12-24: "as big as you want it to be").
//!
//! The page is drawn on a worker thread (a print on a share can be slow to read), from the PDF
//! the list was read from: one with other bytes is refused, so a tag never lands on another print.

use std::sync::mpsc::Receiver;

use serde_json::Value;
use solidcraft_theme::Tokens;

use crate::manufacture_print_rows::tag_colour;
use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, ui_kit};
use solidcraft_engine::panels::Zone;

/// The longest side a page is drawn at, pixels: sharp enough to read a callout at twice the size
/// the view first shows it.
const SIDE_PX: u32 = 2400;
/// The largest print read, bytes (as `print.read`).
const MAX_PRINT_BYTES: u64 = 256 << 20;
/// The side it is drawn at again once zoomed in past [`SIDE_PX`].
const SHARP_PX: u32 = solidcraft_engine::io::print_render::MAX_SIDE_PX;
/// The most the page zooms in, over the whole page showing.
const MOST_ZOOM: f32 = 16.0;
/// The most it zooms in by itself to show a row's callout, and the share of the view's width the
/// callout then takes.
const SHOW_ZOOM: f32 = 8.0;
const SHOW_SHARE: f32 = 0.22;
/// How tall it shows that callout, points.
const SHOW_TEXT: f32 = 20.0;
/// The room a letter takes on a print, line spacing included, as a share of its height squared.
const LETTER_ROOM: f32 = 0.75;
/// The least the page's part of the window drags down to, points.
const LEAST_PAGE: egui::Vec2 = egui::vec2(320.0, 200.0);
/// The corner grip's side and how far from the edge a drag still takes it, points.
const GRIP: f32 = 18.0;
const EDGE: f32 = 6.0;
/// Screens whose sides differ by less than about this share the window's kept place, points.
const SCREEN_STEP: f32 = 160.0;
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
    /// Where the page was drawn last frame, on screen: past the window's own edges once zoomed in.
    shown: Option<egui::Rect>,
    /// The page's part of the window last frame, on screen.
    canvas: egui::Rect,
    /// The page's part of the window while its edge is dragged.
    dragged: Option<egui::Vec2>,
    look: Look,
    /// The longest side the shown picture was drawn at, and the one wanted for this zoom.
    side: u32,
    wanted: u32,
    /// The list's open row last frame, and the one still to be brought into sight.
    open: Option<(u64, u64)>,
    follow: Option<u64>,
}

/// What of the page shows: how far in (1: the whole page) and the page's point, in shares of it, in
/// the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    zoom: f32,
    middle: egui::Vec2,
}

impl Look {
    const WHOLE: Look = Look { zoom: 1.0, middle: egui::vec2(0.5, 0.5) };

    /// The page's size on screen with the whole of it showing in `view`.
    fn fitted(view: egui::Vec2, page: egui::Vec2) -> egui::Vec2 {
        page * (view / page.max(egui::Vec2::splat(1.0))).min_elem()
    }

    /// Where the page lies on screen.
    fn place(self, view: egui::Rect, page: egui::Vec2) -> egui::Rect {
        let size = Self::fitted(view.size(), page) * self.zoom;
        egui::Rect::from_min_size(view.center() - self.middle * size, size)
    }

    /// Never past the page's edges: a side with room to spare is centered.
    fn held(self, view: egui::Vec2, page: egui::Vec2) -> Look {
        let zoom = if self.zoom.is_finite() { self.zoom.clamp(1.0, MOST_ZOOM) } else { 1.0 };
        let size = Self::fitted(view, page) * zoom;
        let hold = |at: f32, view: f32, size: f32| {
            let half = 0.5 * view / size.max(1.0);
            if half >= 0.5 || !at.is_finite() { 0.5 } else { at.clamp(half, 1.0 - half) }
        };
        Look { zoom, middle: egui::vec2(hold(self.middle.x, view.x, size.x), hold(self.middle.y, view.y, size.y)) }
    }

    /// Zoomed by `factor`, what is under `at` staying there.
    fn zoomed(self, factor: f32, at: egui::Pos2, view: egui::Rect, page: egui::Vec2) -> Look {
        let before = self.place(view, page);
        let under = (at - before.min) / before.size().max(egui::Vec2::splat(1.0));
        let zoom = (self.zoom * factor).clamp(1.0, MOST_ZOOM);
        let size = Self::fitted(view.size(), page) * zoom;
        Look { zoom, middle: under + (view.center() - at) / size.max(egui::Vec2::splat(1.0)) }.held(view.size(), page)
    }

    /// Moved to the callout in `area`, of `letters` characters, and in far enough to read it; never
    /// out.
    fn showing(self, area: [f32; 4], letters: usize, view: egui::Vec2, page: egui::Vec2) -> Look {
        let fitted = Self::fitted(view, page);
        let (wide, tall) = ((area[2] - area[0]) * fitted.x, (area[3] - area[1]) * fitted.y);
        // As large as reads easily, with what it is a size of still in sight around it.
        // The text's height is the box's short side for one line; with several, what that many
        // letters leave each other in the box.
        let high = wide.min(tall).min((wide * tall / (LETTER_ROOM * letters.max(1) as f32)).sqrt());
        let read = SHOW_TEXT / high.max(1.0);
        let zoom = read.min(SHOW_SHARE * view.x / wide.max(tall).max(1.0)).clamp(1.0, SHOW_ZOOM).max(self.zoom);
        Look { zoom, middle: egui::vec2(0.5 * (area[0] + area[2]), 0.5 * (area[1] + area[3])) }.held(view, page)
    }
}

/// A page already drawn, kept by the print's fingerprint and the page so going back to it while
/// the view is open never draws it twice. Closing the view lets every kept page go, so the next
/// opening reads the file again and a print changed on disk is refused, not shown from memory.
struct Kept {
    sha: String,
    page: u32,
    side: u32,
    texture: egui::TextureHandle,
    bytes: usize,
}

thread_local! {
    static VIEW: std::cell::RefCell<Option<View>> = const { std::cell::RefCell::new(None) };
    static KEPT: std::cell::RefCell<Vec<Kept>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The page drawn before and the side it was drawn at, newest kept last.
fn kept(sha: &str, page: u32) -> Option<(egui::TextureHandle, u32)> {
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        let at = k.iter().position(|d| d.sha == sha && d.page == page)?;
        let d = k.remove(at);
        let drawn = (d.texture.clone(), d.side);
        k.push(d);
        Some(drawn)
    })
}

/// Keep a drawn page, the oldest let go while the kept pages take more than [`KEPT_BYTES`].
fn keep(sha: &str, page: u32, side: u32, texture: &egui::TextureHandle, bytes: usize) {
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        k.retain(|d| !(d.sha == sha && d.page == page));
        k.push(Kept { sha: sha.to_owned(), page, side, texture: texture.clone(), bytes });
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
    /// The size the window was just dragged to (its page's part, points), to keep.
    pub sized: Option<[u32; 2]>,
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
        canvas: egui::Rect::NOTHING,
        dragged: None,
        look: Look::WHOLE,
        side: 0,
        wanted: SIDE_PX,
        open: None,
        follow: None,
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

/// Draw the view when it is open on this design; `lit` is the row under the pointer in the list and
/// `open` the one open in it (their tags are drawn lit), `prints` is `print.rows`' answer.
pub(crate) fn show(app: &SolveApp, ctx: &egui::Context, prints: &[Value], lit: Option<(u64, u64)>, open: Option<(u64, u64)>) -> Linked {
    let Some(mut view) = VIEW.with(|v| v.borrow_mut().take()) else { return Linked::default() };
    if view.document != app.session.document_id {
        VIEW.with(|v| *v.borrow_mut() = Some(view));
        return Linked::default();
    }
    let Some(print) = prints.iter().find(|p| p["plane"].as_u64() == Some(view.plane)) else {
        // The print came off the model: the view goes with it.
        return Linked::default();
    };
    let rows: Vec<&Value> = print["rows"].as_array().map(|r| r.iter().collect()).unwrap_or_default();
    // A row opened in the list is brought into sight, on its own page.
    if view.open != open {
        view.open = open;
        view.follow = open.filter(|(plane, _)| *plane == view.plane).map(|(_, number)| number);
        let on = view.follow.and_then(|n| rows.iter().find(|r| r["number"].as_u64() == Some(n))).and_then(|r| r["page"].as_u64());
        if let Some(page) = on.and_then(|p| u32::try_from(p).ok()).filter(|p| *p != view.page) {
            turn_to(&mut view, page);
        }
    }
    draw_page(ctx, &mut view);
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
    let most = most_page(room.size());
    let shape = match &view.picture {
        Some(Ok(texture)) => texture.size_vec2(),
        _ => egui::vec2(3.0, 2.0),
    };
    let kept_size = app.preferences.cam_print_window.map(|[w, h]| egui::vec2(w as f32, h as f32));
    let page_size = if large {
        most
    } else {
        // Until it is dragged, as wide as it first shows and as tall as the page then is.
        let first = VIEW_WIDTH - AROUND.x;
        view.dragged.or(kept_size).unwrap_or(shape * (first / shape.x.max(1.0)))
    };
    let page_size = page_size.min(most).max(LEAST_PAGE);
    let wide = (page_size + AROUND).x;
    // Each size keeps the place it was moved to, on each size of screen: a place kept on a large
    // monitor would put it over the list on a laptop.
    let screen = ctx.content_rect().size() / SCREEN_STEP;
    let screen = (screen.x.round() as u32, screen.y.round() as u32);
    let (closed, action) = ui_kit::Window::new(egui::Id::unique(("sc_print_view", large, screen)), "measure", title)
        .label_icons(crate::manufacture_label_icons::for_label)
        .placed(egui::Align2::LEFT_TOP, egui::pos2((room.right() - 16.0 - wide).max(room.left()), room.top() + 16.0))
        .actions("", tr!("ui.close"), None)
        .cards(wide / Tokens::get().form_card_width)
        .show(ctx, true, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (label, tip) = if large {
                    (tr!("ui.print_view.smaller"), tr!("ui.print_view.smaller_tip"))
                } else {
                    (tr!("ui.print_view.larger"), tr!("ui.print_view.larger_tip"))
                };
                if ui_kit::icon_label_button(ui, label, "zoom", true, false).backing_on_hover_text(tip).clicked() {
                    large = !large;
                }
                let whole = ui_kit::button(ui, tr!("ui.print_view.whole"), ui_kit::Button::Enabled(view.look != Look::WHOLE));
                if whole.backing_on_hover_text(tr!("ui.print_view.whole_tip")).clicked() {
                    view.look = Look::WHOLE;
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
                    let texture = texture.clone();
                    linked = page_with_tags(ui, &texture, &mut view, page_size, &rows, lit, crate::prefs::zoom_sign(app) as f32);
                    if !large {
                        linked.sized = edges(ui, &mut view, page_size, most);
                    }
                }
            }
        });
    if let Some(p) = go_to {
        turn_to(&mut view, p);
    }
    // A tag clicked opens its row: it is already in sight, so the page stays where it is.
    if linked.clicked.is_some() {
        view.open = linked.clicked;
        view.follow = None;
    }
    view.large = large;
    if closed || action == ui_kit::Action::Cancel {
        KEPT.with(|k| k.borrow_mut().clear());
        if matches!(view.picture, Some(Err(_))) {
            crate::manufacture_print_rows::forget_pdf((view.document, view.plane));
        }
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

/// Around the page, points: the window's own edges, and its title, buttons, note and footer.
const AROUND: egui::Vec2 = egui::vec2(32.0, 200.0);

/// The largest the page's part of the window goes in `room`.
fn most_page(room: egui::Vec2) -> egui::Vec2 {
    (room - egui::vec2(32.0, 0.0) - AROUND).max(LEAST_PAGE)
}

/// Another page of the print, whole.
fn turn_to(view: &mut View, page: u32) {
    view.page = page;
    view.picture = None;
    view.drawing = None;
    view.waiting = None;
    view.look = Look::WHOLE;
    view.side = 0;
    view.wanted = SIDE_PX;
}

/// Start the page's drawing on a worker, or take its picture once drawn. A page zoomed in on is
/// drawn again, sharper, the picture it has showing meanwhile.
fn draw_page(ctx: &egui::Context, view: &mut View) {
    let has = view.picture.is_some();
    if has && view.side >= view.wanted {
        return;
    }
    if view.drawing.is_none()
        && let Some((texture, side)) = kept(&view.sha, view.page).filter(|(_, side)| !has || *side >= view.wanted)
    {
        view.picture = Some(Ok(texture));
        view.side = side;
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
                // Asked for once, whatever came of it: a page not drawn sharper stays as it is.
                view.side = view.wanted;
                if has && drawn.is_err() {
                    return;
                }
                view.picture = Some(match drawn {
                    Ok(p) => {
                        let image = egui::ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.rgba);
                        let texture = ctx.load_texture(format!("print_view:{}:{}", view.sha, view.page), image, egui::TextureOptions::LINEAR);
                        keep(&view.sha, view.page, view.side, &texture, p.rgba.len());
                        Ok(texture)
                    }
                    Err(fail) => Err(said(fail)),
                });
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                view.drawing = None;
                view.side = view.wanted;
                if !has {
                    view.picture = Some(Err(tr!("ui.print_view.not_drawn", why = "").to_string()));
                }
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
    let side = view.wanted.min(u32::try_from(ctx.input(|i| i.max_texture_side)).unwrap_or(SIDE_PX));
    let started = std::thread::Builder::new().name("print-view".to_owned()).spawn(move || {
        let _ = tx.send(read_and_draw(&pdf, &sha, page, side));
    });
    match started {
        Ok(_) => view.drawing = Some(rx),
        Err(_) if has => view.side = view.wanted,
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

/// A row's tag centre and its callout's box, on a page drawn in `image`.
pub(crate) fn tag_place(image: egui::Rect, area: [f32; 4]) -> (egui::Pos2, egui::Rect) {
    let at = |x: f32, y: f32| egui::pos2(image.left() + x * image.width(), image.top() + y * image.height());
    let callout = egui::Rect::from_min_max(at(area[0], area[1]), at(area[2], area[3]));
    let left = callout.left() - TAG_GAP - TAG_RADIUS;
    let x = if left - TAG_RADIUS >= image.left() { left } else { callout.right() + TAG_GAP + TAG_RADIUS };
    (egui::pos2(x, callout.center().y), callout)
}

/// The page in its part of the window, moved and zoomed by the pointer, with its tags on it, and
/// which tag the pointer is on or clicked. `zoom_way` is -1 where the wheel zooms the other way.
fn page_with_tags(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    view: &mut View,
    size: egui::Vec2,
    rows: &[&Value],
    lit: Option<(u64, u64)>,
    zoom_way: f32,
) -> Linked {
    let t = Tokens::get();
    let (plane, page) = (view.plane, view.page);
    let sheet = texture.size_vec2();
    let area_of = |row: &Value| -> Option<[f32; 4]> {
        let area: Vec<f32> = row["area"].as_array()?.iter().filter_map(Value::as_f64).map(|v| v as f32).collect();
        area.try_into().ok()
    };
    let (canvas, response) = ui.allocate_exact_size(egui::vec2(size.x.min(ui.available_width()), size.y), egui::Sense::click_and_drag());
    if let Some(number) = view.follow.take()
        && let Some(row) = rows.iter().find(|r| r["number"].as_u64() == Some(number))
        && let Some(area) = area_of(row)
    {
        let letters = row["text"].as_str().map_or(1, |t| t.chars().count());
        view.look = view.look.showing(area, letters, canvas.size(), sheet);
    }
    if response.double_clicked() {
        view.look = Look::WHOLE;
    }
    if response.dragged() {
        let across = Look::fitted(canvas.size(), sheet) * view.look.zoom;
        view.look.middle -= response.drag_delta() / across.max(egui::Vec2::splat(1.0));
    }
    if let Some(at) = response.hover_pos() {
        let ctx = ui.ctx().clone();
        let (wheel, _, pinch) = crate::navigation::axis_wheel(&ctx, canvas.height());
        let factor = cad_geom::det::exp(f64::from(wheel * zoom_way * ZOOM_SPEED)) as f32 * pinch;
        if factor.is_finite() && factor > 0.0 && (factor - 1.0).abs() > f32::EPSILON {
            view.look = view.look.zoomed(factor, at, canvas, sheet);
        }
    }
    view.look = view.look.held(canvas.size(), sheet);
    let image = view.look.place(canvas, sheet);
    view.shown = Some(image);
    view.canvas = canvas;
    // Sharper once a pixel of the picture is over a pixel of the screen.
    if image.size().max_elem() * ui.ctx().pixels_per_point() > 1.1 * sheet.max_elem() {
        view.wanted = SHARP_PX;
    }
    ui.painter_at(canvas).rect_filled(canvas, 0.0, t.paper_white);
    let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter_at(canvas).image(texture.id(), image, whole, egui::Color32::WHITE);
    let painter = ui.painter_at(canvas);
    let pointer = response.hover_pos();
    let mut linked = Linked::default();
    let mut placed: Vec<(u64, egui::Pos2, egui::Rect, egui::Color32)> = Vec::new();
    for row in rows {
        let (Some(number), Some(row_page)) = (row["number"].as_u64(), row["page"].as_u64()) else { continue };
        if row_page != u64::from(page) {
            continue;
        }
        let Some(area) = area_of(row) else { continue };
        let (mut centre, callout) = tag_place(image, area);
        // Step down past a tag already on the spot, as the tagged copy does.
        for _ in 0..8 {
            if !placed.iter().any(|(_, c, ..)| (*c - centre).abs().max_elem() < 2.0 * TAG_RADIUS) {
                break;
            }
            centre.y += 2.0 * TAG_RADIUS + 1.0;
        }
        placed.push((number, centre, callout, tag_colour(row)));
    }
    for (number, centre, callout, colour) in &placed {
        let on =
            pointer.is_some_and(|p| egui::Rect::from_center_size(*centre, egui::Vec2::splat(2.0 * TAG_RADIUS)).contains(p) || callout.contains(p));
        if on {
            linked.hovered = Some((plane, *number));
            if response.clicked() {
                linked.clicked = Some((plane, *number));
            }
        }
        // The open row stays lit, filled in; one only under the pointer is outlined.
        let open = view.open == Some((plane, *number));
        let shine = open || on || lit == Some((plane, *number));
        if open {
            painter.rect_filled(callout.expand(3.0), 3.0, t.accent.gamma_multiply(0.18));
            painter.rect_stroke(callout.expand(3.0), 3.0, egui::Stroke::new(2.5, t.accent), egui::StrokeKind::Outside);
        } else if shine {
            painter.rect_stroke(callout.expand(2.0), 2.0, egui::Stroke::new(1.5, *colour), egui::StrokeKind::Outside);
        }
        let ring = if open { t.accent } else { *colour };
        let fill = if open { t.accent } else { t.paper_white };
        let ink = if open { t.paper_white } else { t.paper_ink };
        painter.circle(*centre, TAG_RADIUS, fill, egui::Stroke::new(if shine { 2.5 } else { 1.5 }, ring));
        painter.text(*centre, egui::Align2::CENTER_CENTER, number.to_string(), egui::FontId::proportional(t.font_badge), ink);
    }
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if linked.hovered.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    linked
}

/// How far one point of the wheel zooms, as egui's own.
const ZOOM_SPEED: f32 = 1.0 / 200.0;

/// The page's right and lower edges and the corner grip, dragged to size the window. Gives the
/// size once let go, to keep.
fn edges(ui: &mut egui::Ui, view: &mut View, size: egui::Vec2, most: egui::Vec2) -> Option<[u32; 2]> {
    let page = view.canvas;
    let corner = page.right_bottom();
    let grips = [
        ("right", egui::Rect::from_min_max(egui::pos2(corner.x - EDGE, page.top()), corner), egui::vec2(1.0, 0.0)),
        ("lower", egui::Rect::from_min_max(egui::pos2(page.left(), corner.y - EDGE), corner), egui::vec2(0.0, 1.0)),
        ("corner", egui::Rect::from_min_max(corner - egui::Vec2::splat(GRIP), corner), egui::vec2(1.0, 1.0)),
    ];
    let mut kept = None;
    for (name, at, way) in grips {
        let response = ui.interact(at, ui.scope_id().with(("print_view_edge", name)), egui::Sense::drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(match name {
                "right" => egui::CursorIcon::ResizeHorizontal,
                "lower" => egui::CursorIcon::ResizeVertical,
                _ => egui::CursorIcon::ResizeNwSe,
            });
        }
        if response.dragged() {
            view.dragged = Some((view.dragged.unwrap_or(size) + response.drag_delta() * way).min(most).max(LEAST_PAGE));
        }
        if response.drag_stopped() {
            kept = view.dragged.map(|v| [v.x.round() as u32, v.y.round() as u32]);
        }
        crate::scenario::publish_target(&format!("print_view:{name}"), at);
    }
    let t = Tokens::get();
    for k in 1..=3 {
        let off = 4.0 * k as f32;
        let line = [corner - egui::vec2(off, 1.0), corner - egui::vec2(1.0, off)];
        ui.painter().line_segment(line, egui::Stroke::new(1.5, t.text_dim));
    }
    kept
}

/// Where the page shows and whether its picture is drawn (for the tests).
#[cfg(test)]
pub(crate) fn shown() -> Option<(egui::Rect, bool)> {
    VIEW.with(|v| v.borrow().as_ref().and_then(|k| Some((k.shown?, matches!(k.picture, Some(Ok(_)))))))
}

/// The page's part of the window on screen and how far in it is zoomed (for the tests).
#[cfg(test)]
pub(crate) fn looked() -> (egui::Rect, f32) {
    VIEW.with(|v| v.borrow().as_ref().map_or((egui::Rect::NOTHING, 0.0), |k| (k.canvas, k.look.zoom)))
}

/// The view's error, if the page could not be drawn.
pub(crate) fn error() -> Option<String> {
    VIEW.with(|v| v.borrow().as_ref().and_then(|k| k.picture.as_ref().and_then(|p| p.as_ref().err().cloned())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row opened in the list shows its callout's text at one height, however many lines it has
    /// (Verify Vera, 2026-12-24), and a short one along the sheet or up it.
    #[test]
    fn an_opened_callout_is_shown_large_enough_to_read() {
        // An 11 x 17 sheet in a large window, text 0.1 in high.
        let (page, view) = (egui::vec2(1700.0, 1100.0), egui::vec2(1500.0, 1000.0));
        let fitted = Look::fitted(view, page);
        let em = 0.1 / 17.0 * fitted.x;
        for (letters, lines, up) in [(5, 1, false), (5, 1, true), (30, 3, false), (24, 2, false)] {
            let (along, across) = (0.6 * em * (letters / lines) as f32, em * (1.0 + 1.3 * (lines - 1) as f32));
            let size = if up { egui::vec2(across, along) } else { egui::vec2(along, across) };
            let (at, size) = ([0.4, 0.4], [size.x / fitted.x, size.y / fitted.y]);
            let look = Look::WHOLE.showing([at[0], at[1], at[0] + size[0], at[1] + size[1]], letters, view, page);
            let high = em * look.zoom;
            assert!((0.75 * SHOW_TEXT..1.35 * SHOW_TEXT).contains(&high), "{letters} letters on {lines} lines: {high}");
        }
    }
}
