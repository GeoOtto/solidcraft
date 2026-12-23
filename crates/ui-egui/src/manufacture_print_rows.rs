//! The Manufacture tab's INSPECT > Print Callouts card (cam-plan "Print callouts onto the
//! model", piece 2 screen): every balloon of a print put on the model, as printed, with
//! **Accept** and **Leave off** (George's words, via Iggy 2026-12-20).
//!
//! - Accept turns the row's "(not OK'd)" note into a toleranced dimension
//!   (`print.accept`). A row the model is outside of shows both values and asks "Accept anyway",
//!   by itself; a row more than one size fits shows each size to pick; a row with no tolerance on
//!   the print or its title block takes a typed ±.
//! - Accept all takes only the rows that fit inside their limits with one size.
//! - Leave off takes the row's note away and keeps it off (`print.leave_off`).
//! - Hovering a row lights the faces it was matched to.
//! - **Read print** finds the part's approved print where ProShop keeps it (`print.find`) and
//!   reads it onto the model (`print.read`): every row comes on waiting for a person. Only when
//!   none is found, or two could be it, does it ask for the PDF; **Other print...** always asks.
//! - **Read scanned print** picks a scanned print and the spans file its numbers were read into
//!   off its picture (`print.read` with `scan_spans`). Each scan row shows its piece of the
//!   picture, cut from the PDF (checked by its SHA-256 against the one read; the design keeps no
//!   picture), and is accepted only by itself, looking at it. A scan row with no piece can't be
//!   accepted.
//!
//! The list is read again (`print.rows`, read only) whenever the design changes.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::doc::display_units::{format_length, unit_scale};
#[cfg(not(target_arch = "wasm32"))]
use solidcraft_engine::io::print_read::PagePicture;
/// No PDF pictures are read in the browser build.
#[cfg(target_arch = "wasm32")]
type PagePicture = ();
use solidcraft_kernel::api::record::Vec3;

use crate::{SolveApp, ui_kit};

/// The ribbon command this file answers.
pub const PRINT_ROWS: &str = "print.rows";
const ACCEPT: &str = "print.accept";
const LEAVE_OFF: &str = "print.leave_off";
const ZERO_MOVE: &str = "print.zero_move";
const READ: &str = "print.read";
const NOTE_FACE: &str = "print.note_face";
#[cfg(target_arch = "wasm32")]
const TAGGED: &str = "print.tagged_copy";
/// The largest print PDF read for a scan row's picture, bytes (as `print.read`).
const MAX_PRINT_BYTES: u64 = 256 << 20;
/// A scan row's picture is drawn at most this tall, points.
const PICTURE_HEIGHT: f32 = 56.0;
/// How far past a limit a size still counts as inside, mm (as the engine's check).
const LIMIT_SLACK_MM: f64 = 1e-5;
/// Decimal places sizes are shown to, in the shop's unit.
const PLACES: u8 = 4;

/// The open card.
struct Card {
    document: String,
    /// The model revision the list was read on.
    read: u64,
    reply: Result<Value, String>,
    /// Typed ± per (plane, balloon), in the shop's unit.
    typed: HashMap<(u64, u64), String>,
    /// An outside row whose "Accept anyway" is showing.
    asking: Option<(u64, u64, Option<usize>)>,
    /// The faces of the row under the pointer last frame.
    hovered: Vec<Sel>,
    /// Each print's page pictures, read from its PDF once, by (plane, page).
    pages: HashMap<(u64, u32), Result<Vec<PagePicture>, String>>,
    /// Each scan row's picture, by (plane, balloon).
    pictures: HashMap<(u64, u64), Result<egui::TextureHandle, String>>,
    /// "Point at face" pressed for (plane, balloon): the next face clicked on the model is the one.
    pointing: Option<(u64, u64)>,
    /// The prints Read print found but could not settle on, and why: a person picks one.
    choices: Vec<String>,
    choices_why: String,
    /// The row lit from the print view last frame (its tag under the pointer), outlined here.
    linked: Option<(u64, u64)>,
    /// A row whose tag was clicked on the print: the list scrolls to it once.
    scroll_to: Option<(u64, u64)>,
}

/// What the worker looking for the approved print answers: the print to read, else the prints to
/// pick from, and why.
type Found = Result<(Option<String>, Vec<String>, Option<String>), String>;

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// Where each print's PDF was read from, by (design, plane): scan rows' pictures are cut from it.
    static PDFS: RefCell<HashMap<(String, u64), String>> = RefCell::new(HashMap::new());
    /// A scanned print picked, waiting for its spans file to be picked.
    static SPANS_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    /// A print picked for a tagged copy, waiting for where the copy goes: its plane and PDF.
    static TAGGED_FOR: RefCell<Option<(u64, String)>> = const { RefCell::new(None) };
    /// A print being read on a worker thread (so the window keeps drawing): its PDF, its spans
    /// file, and the worker's answer.
    #[cfg(not(target_arch = "wasm32"))]
    static READING: RefCell<Option<(String, Option<String>, std::sync::mpsc::Receiver<Result<(), String>>)>> = const { RefCell::new(None) };
    /// A tagged copy being written on a worker: its file, how many tags it has and how many were
    /// left out.
    #[cfg(not(target_arch = "wasm32"))]
    static TAGGING: RefCell<Option<std::sync::mpsc::Receiver<Result<(String, u64, usize), String>>>> = const { RefCell::new(None) };
    /// The approved print being looked for on a worker thread (a share can be slow to list), for
    /// the design it was asked on.
    #[cfg(not(target_arch = "wasm32"))]
    static FINDING: RefCell<Option<(String, std::sync::mpsc::Receiver<Found>)>> = const { RefCell::new(None) };
}

/// Looks for the part's approved print (Vera: on a worker on the desktop, so a slow share never
/// stops the window), from the customers folder in Preferences; nothing set, no scan.
#[cfg(not(target_arch = "wasm32"))]
fn start_find(app: &mut SolveApp) -> Option<Found> {
    let folder = Some(app.preferences.cam_customers_folder.trim().to_owned()).filter(|f| !f.is_empty());
    let input = solidcraft_engine::cmd::print_find_input(&app.session, folder);
    let look = move || solidcraft_engine::cmd::print_find_ahead(&input).map(|f| (f.path, f.choices, f.why));
    if FINDING.with(|f| f.borrow().is_some()) {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (sent, keep) = (look.clone(), look);
    let started = std::thread::Builder::new().name("print-find".into()).spawn(move || {
        let _ = tx.send(sent());
    });
    if started.is_ok() {
        app.set_localized_status(tr!("ui.print_rows.finding").to_string(), false);
        FINDING.with(|f| *f.borrow_mut() = Some((app.session.document_id.clone(), rx)));
        return None;
    }
    Some(keep())
}

/// The browser has no shop folder to look in: the print is picked.
#[cfg(target_arch = "wasm32")]
fn start_find(_: &mut SolveApp) -> Option<Found> {
    Some(Ok((None, Vec::new(), None)))
}

/// The worker's answer once it is in (asked again shortly until then), on the design it was asked
/// on; an answer for another design is dropped.
#[cfg(not(target_arch = "wasm32"))]
fn finish_find(app: &SolveApp, ctx: &egui::Context) -> Option<Found> {
    use std::sync::mpsc::TryRecvError;
    let done = FINDING.with(|f| {
        let mut f = f.borrow_mut();
        let answer = match f.as_ref().map(|(_, rx)| rx.try_recv()) {
            None => return None,
            Some(Err(TryRecvError::Empty)) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
                return None;
            }
            Some(Ok(answer)) => answer,
            Some(Err(TryRecvError::Disconnected)) => Err("the approved print could not be looked for".to_owned()),
        };
        f.take().map(|(document, _)| (document, answer))
    });
    done.filter(|(document, _)| *document == app.session.document_id).map(|(_, answer)| answer)
}

/// Whether the approved print is being looked for.
fn finding() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        FINDING.with(|f| f.borrow().is_some())
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}

/// Acts on what the looking found: reads the one print, else lists the prints to pick from on the
/// card (Vera: never the newest in place of a missing revision), else opens the file picker.
fn found(app: &mut SolveApp, card: &mut Card, answer: Found) {
    card.choices.clear();
    card.choices_why.clear();
    match answer {
        Ok((Some(path), _, why)) => {
            if let Some(why) = why {
                app.set_status(why, false);
            }
            start_read(app, path, None);
            return;
        }
        Ok((None, choices, why)) if !choices.is_empty() => {
            card.choices = choices;
            card.choices_why = why.unwrap_or_default();
            app.set_localized_status(tr!("ui.print_rows.read_pick", why = &card.choices_why).to_string(), true);
            return;
        }
        Ok((None, _, why)) => {
            let why = why.unwrap_or_default();
            app.set_localized_status(tr!("ui.print_rows.read_pick", why = &why).to_string(), true);
        }
        Err(e) => app.set_status(e, true),
    }
    app.pick_file(tr!("ui.print_rows.read"), &["pdf"], |app, path| {
        if let Some(path) = path {
            start_read(app, path, None);
        }
    });
}

/// Starts reading a print: on a worker thread on the desktop, then (once it is read) put on the
/// model as one command, which takes the worker's reading.
fn start_read(app: &mut SolveApp, path: String, spans: Option<String>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if READING.with(|r| r.borrow().is_some()) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (p, sp) = (path.clone(), spans.clone());
        let started = std::thread::Builder::new().name("print-read".into()).spawn(move || {
            let _ = tx.send(solidcraft_engine::cmd::print_read_ahead(&p, sp.as_deref()));
        });
        if started.is_ok() {
            let file = std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
            // The text carries the file's name: shown as built.
            app.set_localized_status(tr!("ui.print_rows.reading", file = &file).to_string(), false);
            READING.with(|r| *r.borrow_mut() = Some((path, spans, rx)));
            return;
        }
    }
    read_print(app, &path, spans.as_deref());
}

/// Whether a print is being read on the worker.
fn reading() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        READING.with(|r| r.borrow().is_some())
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}

/// Puts a print read on the worker on the model once it is done (asked again shortly until then).
#[cfg(not(target_arch = "wasm32"))]
fn finish_read(app: &mut SolveApp, ctx: &egui::Context) {
    use std::sync::mpsc::TryRecvError;
    let done = READING.with(|r| {
        let mut r = r.borrow_mut();
        let answer = match r.as_ref().map(|(_, _, rx)| rx.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return None,
            Some(Ok(answer)) => answer,
            Some(Err(TryRecvError::Disconnected)) => Err("the print could not be read".to_owned()),
        };
        r.take().map(|(path, spans, _)| (path, spans, answer))
    });
    match done {
        Some((path, spans, Ok(()))) => read_print(app, &path, spans.as_deref()),
        Some((_, _, Err(e))) => app.set_status(e, true),
        None if reading() => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
        None => {}
    }
}

/// Whether `id` is this file's command.
pub fn handles(id: &str) -> bool {
    id == PRINT_ROWS
}

/// A ribbon click: opens the card, or closes it when open.
pub fn start(app: &mut SolveApp, _id: &str) {
    if open(app) {
        close(app);
        return;
    }
    let mut card = Card {
        document: app.session.document_id.clone(),
        read: u64::MAX,
        reply: Ok(Value::Null),
        typed: HashMap::new(),
        asking: None,
        hovered: Vec::new(),
        pages: HashMap::new(),
        pictures: HashMap::new(),
        pointing: None,
        choices: Vec::new(),
        choices_why: String::new(),
        linked: None,
        scroll_to: None,
    };
    refresh(app, &mut card);
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

/// The prints on the model, in the Manufacture panel (George, 2026-12-21: "can we also show the
/// pmi on the manufacturing panel?"): a box a print to show or hide its callouts and dimensions
/// (its plane and its top and right planes together), how many are OK'd and waiting, and a button
/// opening the Print Callouts card. Read straight from the design: no command a frame.
pub(crate) fn panel_section(app: &mut SolveApp, ui: &mut egui::Ui) {
    let prints: Vec<(Vec<u64>, String, bool, usize, usize)> = {
        let doc = &app.session.doc;
        doc.manufacture
            .prints
            .iter()
            .filter_map(|p| {
                let main = doc.annotations.plane(p.plane)?;
                let planes =
                    std::iter::once(p.plane).chain(p.views.iter().map(|v| v.plane)).filter(|id| doc.annotations.plane(*id).is_some()).collect();
                let ok = p.rows.iter().filter(|r| r.accepted).count();
                let noted = |r: &solidcraft_engine::doc::manufacture_print::PrintRow| r.note.is_some_and(|n| doc.notes.iter().any(|x| x.id == n));
                let waiting = p.rows.iter().filter(|r| !r.accepted && !r.left_off && noted(r)).count();
                Some((planes, main.name.clone(), !main.hidden, ok, waiting))
            })
            .collect()
    };
    let mut toggle: Option<(Vec<u64>, bool)> = None;
    let mut card = false;
    ui_kit::section(ui, "sc_cam_print", tr!("ui.cam.print"), true, |ui| {
        if prints.is_empty() {
            ui_kit::text(ui, tr!("ui.cam.print_none"), ui_kit::Text::Note("cam_print_none"));
        }
        for (n, (planes, name, shown, ok, waiting)) in prints.iter().enumerate() {
            ui.push_id(("cam_print", n), |ui| {
                let mut on = *shown;
                if ui_kit::checkbox(ui, name, &mut on).on_hover_text(tr!("ui.cam.print_show_tip")).changed() {
                    toggle = Some((planes.clone(), !on));
                }
                let counts = tr!("ui.cam.print_counts", ok = &ok.to_string(), waiting = &waiting.to_string());
                ui_kit::text(ui, &counts, ui_kit::Text::Cell);
            });
        }
        if ui_kit::icon_label_button(ui, tr!("cmd.print_rows"), "measure", true, false).clicked() {
            card = true;
        }
    });
    if let Some((planes, hidden)) = toggle {
        // The print's planes together: one undo step, all or none (Vera).
        let steps: Vec<(&str, Value)> =
            planes.iter().map(|plane| ("annotation.plane.edit", json!({"plane": plane, "set": {"hidden": hidden}}))).collect();
        if let Err(e) = app.run_as_one(&steps) {
            app.set_status(e, true);
        }
    }
    if card && !open(app) {
        start(app, PRINT_ROWS);
    }
}

/// Whether the card is open on the open design.
pub fn open(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| k.document == app.session.document_id))
}

/// Closes the card.
pub fn close(_app: &mut SolveApp) {
    CARD.with(|c| *c.borrow_mut() = None);
    #[cfg(not(target_arch = "wasm32"))]
    crate::manufacture_print_view::close_view();
}

fn refresh(app: &mut SolveApp, card: &mut Card) {
    if card.read == app.session.revision {
        return;
    }
    card.read = app.session.revision;
    card.reply = app.run(PRINT_ROWS, json!({})).map_err(|e| e.to_string());
}

/// Does the card light anything now?
pub(crate) fn lights(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| k.document == app.session.document_id && !k.hovered.is_empty()))
}

/// The faces of the row under the pointer.
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    CARD.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|k| k.document == app.session.document_id && k.read == app.session.revision)
            .map_or_else(Vec::new, |k| k.hovered.clone())
    })
}

fn faces(size: &Value) -> Vec<Sel> {
    size["faces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some(Sel::Face {
                body: f["body"].as_str()?.to_string(),
                index: usize::try_from(f["index"].as_u64()?).ok()?,
                point: Vec3::new(0.0, 0.0, 0.0),
            })
        })
        .collect()
}

/// Draw the card when it is open. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    // Said with the list closed too: the copy was asked for, and its worker goes on.
    #[cfg(not(target_arch = "wasm32"))]
    finish_tagged(app, ctx);
    let Some(mut card) = CARD.with(|c| c.borrow_mut().take()) else { return };
    if card.document != app.session.document_id {
        // Another design is open: a "Point at face" waiting here is dropped (Vera).
        card.pointing = None;
        CARD.with(|c| *c.borrow_mut() = Some(card));
        return;
    }
    let keep = crate::manufacture_window::in_shop_unit(app, |app| draw(app, ctx, &mut card));
    if keep {
        CARD.with(|c| *c.borrow_mut() = Some(card));
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        crate::manufacture_print_view::close_view();
    }
}

/// What a click in the card asks for, run after the card is drawn.
enum Ask {
    Accept {
        plane: u64,
        row: Value,
    },
    AcceptAll {
        plane: u64,
    },
    LeaveOff {
        plane: u64,
        number: u64,
    },
    ReadPrint,
    /// One of the prints Read print found, picked.
    ReadChoice(String),
    ReadOther,
    ReadScan,
    SpansFor(String),
    ShowPrint {
        plane: u64,
    },
    PointAt {
        plane: u64,
        number: u64,
    },
    /// "Point at face" given up (its button pressed again).
    PointCancel,
    ZeroMove {
        plane: u64,
    },
    /// "Tagged copy": the print's PDF (asked for when not known), then where the copy goes.
    TaggedCopy {
        plane: u64,
    },
    TaggedSave {
        plane: u64,
        pdf: String,
    },
    /// "Show print": the print beside the list, its PDF asked for when not known.
    ViewPrint {
        plane: u64,
    },
}

/// The card; `false` once it is closed.
fn draw(app: &mut SolveApp, ctx: &egui::Context, card: &mut Card) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        finish_read(app, ctx);
        if let Some(answer) = finish_find(app, ctx) {
            found(app, card, answer);
        }
    }
    refresh(app, card);
    // "Point at face" waiting for a face: the first face clicked on the model takes the note.
    // Esc gives up "Point at face" (Vera): a face picked after it does nothing.
    // Esc is taken here, so it gives up only the pointing and the card stays open.
    if card.pointing.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        card.pointing = None;
        app.set_localized_status(tr!("ui.print_rows.point_cancelled").to_string(), false);
    }
    if let Some((plane, number)) = card.pointing
        && let Some(face) = selected_face(app)
    {
        card.pointing = None;
        point_at(app, card, plane, number, face);
    }
    let pointing = card.pointing;
    let busy = reading() || finding();
    let unit = crate::length_input::unit(&app.session.doc).to_string();
    let len = |mm: f64| format_length(mm, &unit, PLACES);
    let title = tr!("cmd.print_rows").to_string();
    let (pivot, at) = crate::shell::floating_editor_anchor(app, ctx);
    let mut hovered: Vec<Sel> = Vec::new();
    // The row under the pointer in the list: its tag is lit on the print.
    let mut row_hovered: Option<(u64, u64)> = None;
    let (linked, scroll_to) = (card.linked, card.scroll_to.take());
    let mut ask: Option<Ask> = None;
    if let Some(pdf) = SPANS_FOR.with(|c| c.borrow_mut().take()) {
        ask = Some(Ask::SpansFor(pdf));
    }
    if let Some((plane, pdf)) = TAGGED_FOR.with(|c| c.borrow_mut().take()) {
        ask = Some(Ask::TaggedSave { plane, pdf });
    }
    let typed = &mut card.typed;
    let asking = &mut card.asking;
    let pages = &mut card.pages;
    let pictures = &mut card.pictures;
    let (choices, choices_why) = (&card.choices, card.choices_why.as_str());
    let document = app.session.document_id.clone();
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_print_rows"), "measure", &title)
        .placed(pivot, at)
        .actions("", tr!("ui.close"), None)
        .show(ctx, true, |ui| {
            if ui_kit::button(ui, tr!("ui.print_rows.read"), ui_kit::Button::Enabled(!busy)).on_hover_text(tr!("ui.print_rows.read_tip")).clicked() {
                ask = Some(Ask::ReadPrint);
            }
            if ui_kit::button(ui, tr!("ui.print_rows.read_other"), ui_kit::Button::Enabled(!busy))
                .on_hover_text(tr!("ui.print_rows.read_other_tip"))
                .clicked()
            {
                ask = Some(Ask::ReadOther);
            }
            if ui_kit::button(ui, tr!("ui.print_rows.read_scan_button"), ui_kit::Button::Enabled(!busy))
                .on_hover_text(tr!("ui.print_rows.read_scan_tip"))
                .clicked()
            {
                ask = Some(Ask::ReadScan);
            }
            if !choices.is_empty() {
                ui_kit::text(ui, &tr!("ui.print_rows.choices", why = choices_why), ui_kit::Text::Note("print_rows_choices"));
                for (n, path) in choices.iter().enumerate() {
                    let file = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |f| f.to_string_lossy().into_owned());
                    ui.push_id(("print_rows_choice", n), |ui| {
                        if ui_kit::button(ui, &file, ui_kit::Button::Enabled(!busy)).on_hover_text(path).clicked() {
                            ask = Some(Ask::ReadChoice(path.clone()));
                        }
                    });
                }
            }
            let reply = match &card.reply {
                Ok(v) => v,
                Err(e) => {
                    ui_kit::text(ui, e, ui_kit::Text::Error("print_rows_error"));
                    return;
                }
            };
            let prints = reply["prints"].as_array().cloned().unwrap_or_default();
            if prints.is_empty() {
                ui_kit::text(ui, tr!("ui.print_rows.none"), ui_kit::Text::Note("print_rows_none"));
                return;
            }
            for print in &prints {
                let Some(plane) = print["plane"].as_u64() else { continue };
                let name = print["name"].as_str().unwrap_or_default();
                let sha = print["sha256"].as_str().unwrap_or_default();
                let pdf = PDFS.with(|c| c.borrow().get(&(document.clone(), plane)).cloned());
                ui_kit::section(ui, ("sc_print_rows_print", plane), name, true, |ui| {
                    let confirmed = print["confirmed"].as_u64().unwrap_or(0);
                    let label = tr!("ui.print_rows.accept_all", count = &confirmed.to_string());
                    if ui_kit::button(ui, label, ui_kit::Button::Enabled(confirmed > 0)).on_hover_text(tr!("ui.print_rows.accept_all_tip")).clicked()
                    {
                        ask = Some(Ask::AcceptAll { plane });
                    }
                    // A copy of the print with each row's number beside its callout (George,
                    // 2026-12-21: "show the pdf with the tags").
                    if ui_kit::button(ui, tr!("ui.print_rows.tagged"), ui_kit::Button::Enabled(!busy))
                        .on_hover_text(tr!("ui.print_rows.tagged_tip"))
                        .clicked()
                    {
                        ask = Some(Ask::TaggedCopy { plane });
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if ui_kit::button(ui, tr!("ui.print_rows.view"), ui_kit::Button::Enabled(!busy))
                        .on_hover_text(tr!("ui.print_rows.view_tip"))
                        .clicked()
                    {
                        ask = Some(Ask::ViewPrint { plane });
                    }
                    // Where the print's dimensions are measured from, when that is not the
                    // model's origin, and the press that moves the part there.
                    let zero = &print["zero"];
                    if zero["at_origin"] == false {
                        let at: Vec<String> = ["X", "Y", "Z"]
                            .iter()
                            .zip(zero["zero_mm"].as_array().into_iter().flatten())
                            .filter_map(|(axis, mm)| mm.as_f64().map(|mm| format!("{axis} {}", len(mm))))
                            .collect();
                        ui_kit::text(ui, &tr!("ui.print_rows.zero", at = &at.join(", ")), ui_kit::Text::Note("print_rows_zero"));
                        if ui_kit::button(ui, tr!("ui.print_rows.zero_move"), ui_kit::Button::Enabled(!busy))
                            .on_hover_text(tr!("ui.print_rows.zero_move_tip"))
                            .clicked()
                        {
                            ask = Some(Ask::ZeroMove { plane });
                        }
                    }
                    for row in print["rows"].as_array().into_iter().flatten() {
                        let Some(number) = row["number"].as_u64() else { continue };
                        // The balloon and callout on one line, its state and buttons on the next
                        // (each at its own width, so the rows line up down the card).
                        let response = ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui_kit::text(ui, &format!("F{number}"), ui_kit::Text::MonoInline);
                                ui_kit::text(ui, row["text"].as_str().unwrap_or_default(), ui_kit::Text::Inline);
                            });
                            ui.horizontal_wrapped(|ui| row_actions(ui, row, plane, number, &len, &unit, typed, asking, &mut ask));
                            // A row's note can be pointed at the face it means ("HARDEN THIS
                            // FACE"), waiting or OK'd as a note; pressed again it gives up.
                            if row["state"] == "waiting" || row["kept_as_note"].as_bool() == Some(true) {
                                ui.horizontal(|ui| {
                                    if pointing == Some((plane, number)) {
                                        ui_kit::text(ui, tr!("ui.print_rows.point_click"), ui_kit::Text::Inline);
                                        if ui_kit::button(ui, tr!("ui.cancel"), ui_kit::Button::Small).clicked() {
                                            ask = Some(Ask::PointCancel);
                                        }
                                    } else if ui_kit::button(ui, tr!("ui.print_rows.point"), ui_kit::Button::Small)
                                        .on_hover_text(tr!("ui.print_rows.point_tip"))
                                        .clicked()
                                    {
                                        ask = Some(Ask::PointAt { plane, number });
                                    }
                                });
                            }
                        });
                        if response.response.hovered() || ui.rect_contains_pointer(response.response.rect) {
                            hovered = row["sizes"].as_array().and_then(|s| s.first()).map(faces).unwrap_or_default();
                            row_hovered = Some((plane, number));
                        }
                        // Lit from its tag on the print: outlined, its faces lit, and scrolled to
                        // when the tag was clicked.
                        if linked == Some((plane, number)) {
                            let t = solidcraft_theme::Tokens::get();
                            ui.painter().rect_stroke(
                                response.response.rect.expand(2.0),
                                3.0,
                                egui::Stroke::new(2.0, t.accent),
                                egui::StrokeKind::Outside,
                            );
                            hovered = row["sizes"].as_array().and_then(|s| s.first()).map(faces).unwrap_or_default();
                        }
                        if scroll_to == Some((plane, number)) {
                            response.response.scroll_to_me(Some(egui::Align::Center));
                        }
                        if row["scan"].as_bool() == Some(true) && row["state"] != "accepted" {
                            let picture = row_picture(ui.ctx(), pages, pictures, plane, sha, pdf.as_deref(), row);
                            let failed = matches!(picture, Some(Err(_)));
                            match picture {
                                Some(Ok(texture)) => {
                                    ui.add(egui::Image::new(&texture).max_size(egui::vec2(ui.available_width(), PICTURE_HEIGHT)).shrink_to_fit())
                                        .on_hover_text(tr!("ui.print_rows.scan_picture_tip"));
                                }
                                Some(Err(why)) => {
                                    ui_kit::text(ui, &tr!("ui.print_rows.no_picture", why = &why), ui_kit::Text::Note("print_rows_no_picture"));
                                }
                                None => {}
                            }
                            // The PDF not known (or not the one read): ask where it is.
                            if !row["crop"].is_null()
                                && (pdf.is_none() || failed)
                                && ui_kit::button(ui, tr!("ui.print_rows.show_print"), ui_kit::Button::Small)
                                    .on_hover_text(tr!("ui.print_rows.show_print_tip"))
                                    .clicked()
                            {
                                ask = Some(Ask::ShowPrint { plane });
                            }
                        }
                    }
                });
            }
        });
    // The print beside the list, its tags linked both ways with the rows.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let prints = card.reply.as_ref().ok().and_then(|r| r["prints"].as_array().cloned()).unwrap_or_default();
        let from_print = crate::manufacture_print_view::show(app, ctx, &prints, row_hovered);
        if from_print.clicked.is_some() {
            card.scroll_to = from_print.clicked;
        }
        if from_print.hovered != card.linked {
            ctx.request_repaint();
        }
        card.linked = from_print.hovered.or(from_print.clicked);
    }
    let was = !card.hovered.is_empty();
    card.hovered = hovered;
    if was || !card.hovered.is_empty() {
        ctx.request_repaint();
    }
    if let Some(ask) = ask {
        run_ask(app, card, ask);
    }
    !(closed || action == ui_kit::Action::Cancel)
}

/// The row's state, and its buttons while it waits.
#[allow(clippy::too_many_arguments)]
fn row_actions(
    ui: &mut egui::Ui,
    row: &Value,
    plane: u64,
    number: u64,
    len: &dyn Fn(f64) -> String,
    unit: &str,
    typed: &mut HashMap<(u64, u64), String>,
    asking: &mut Option<(u64, u64, Option<usize>)>,
    ask: &mut Option<Ask>,
) {
    match row["state"].as_str() {
        Some("accepted") => {
            ui_kit::text(ui, tr!("ui.print_rows.accepted"), ui_kit::Text::Inline);
            return;
        }
        Some("not_on_model") => {
            let why = row["why"].as_str().unwrap_or_default();
            ui_kit::text(ui, &tr!("ui.print_rows.not_on_model", why = why), ui_kit::Text::Inline);
            // A row matched to the model (its note or dimension was deleted) can be accepted again.
            if row["sizes"].as_array().is_none_or(Vec::is_empty) {
                return;
            }
        }
        Some("left_off") => {
            ui_kit::text(ui, tr!("ui.print_rows.left_off"), ui_kit::Text::Inline);
        }
        _ => {}
    }
    // Read from a scan: said so, and with no piece of the picture it can't be checked, so only
    // Leave off.
    if row["scan"].as_bool() == Some(true) {
        ui_kit::text(ui, tr!("ui.print_rows.scan"), ui_kit::Text::Inline);
        if row["crop"].is_null() {
            let why = row["no_crop"].as_str().unwrap_or_default();
            ui_kit::text(ui, &tr!("ui.print_rows.no_picture", why = why), ui_kit::Text::Inline);
            if row["state"].as_str() == Some("waiting") && ui_kit::button(ui, tr!("ui.print_rows.leave_off"), ui_kit::Button::Small).clicked() {
                *ask = Some(Ask::LeaveOff { plane, number });
            }
            return;
        }
    }
    let sizes = row["sizes"].as_array().cloned().unwrap_or_default();
    let model = sizes.first().and_then(|s| s["model_mm"].as_f64());
    let status = row["status"].as_str().unwrap_or_default();
    let has_tolerance = row["tolerance_from"].is_string();
    let key = (plane, number);
    // A typed ± when the print gives none.
    let mut tolerance = None;
    // A thread is checked with a gauge, not a ± (it goes on as its note).
    let thread = row["kind"].as_str() == Some("thread");
    if !has_tolerance && !sizes.is_empty() && !thread {
        let text = typed.entry(key).or_default();
        ui_kit::text(ui, tr!("ui.print_rows.typed_label"), ui_kit::Text::Inline);
        ui.allocate_ui(egui::vec2(80.0, ui.spacing().interact_size.y), |ui| {
            ui_kit::text_field_tip(ui, text, "±", tr!("ui.print_rows.typed_tip"));
        });
        tolerance = text.trim().trim_start_matches('±').parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).map(|v| v / unit_scale(unit).0);
    }
    let mut accept = |pick: Option<usize>, outside_ok: bool| {
        let mut r = json!({"number": number, "outside_ok": outside_ok});
        if let Some(k) = pick {
            r["pick"] = json!(k);
        }
        if let Some(t) = tolerance {
            r["plus_mm"] = json!(t);
            r["minus_mm"] = json!(t);
        }
        *ask = Some(Ask::Accept { plane, row: r });
    };
    // Accept always goes through (George): a row with no tolerance, or one that can't be a
    // dimension yet, is kept as its note, OK'd, and the status line says so.
    let print = row["print_mm"].as_f64();
    // Outside the print's limits: both values, and a second press "Accept anyway", sent alone.
    // True when "Accept anyway" is pressed.
    let mut outside = |ui: &mut egui::Ui, pick: Option<usize>, mm: Option<f64>, label: String| -> bool {
        let text = tr!("ui.print_rows.outside", model = &mm.map(len).unwrap_or_default(), print = &print.map(len).unwrap_or_default());
        ui_kit::text(ui, &text, ui_kit::Text::Report("print_rows_outside", true));
        if *asking == Some((plane, number, pick)) {
            if ui_kit::button(ui, tr!("ui.print_rows.accept_anyway"), ui_kit::Button::Enabled(true))
                .on_hover_text(tr!("ui.print_rows.accept_anyway_tip"))
                .clicked()
            {
                *asking = None;
                return true;
            }
        } else if ui_kit::button(ui, label, ui_kit::Button::Enabled(true)).clicked() {
            *asking = Some((plane, number, pick));
        }
        false
    };
    match status {
        "outside" => {
            if outside(ui, None, model, tr!("ui.print_rows.accept").to_string()) {
                accept(None, true);
            }
        }
        "several" => {
            ui_kit::text(ui, tr!("ui.print_rows.pick"), ui_kit::Text::Inline);
            let limits = match (print, row["upper_mm"].as_f64(), row["lower_mm"].as_f64()) {
                (Some(n), Some(u), Some(l)) => Some((n + l, n + u)),
                _ => None,
            };
            // One button a size: the sizes inside the print's limits when any are (the ones
            // outside would only be wrong), each size once however many places have it.
            let outside_of = |mm: f64| limits.is_some_and(|(lo, hi)| mm < lo - LIMIT_SLACK_MM || mm > hi + LIMIT_SLACK_MM);
            let any_inside = sizes.iter().filter_map(|s| s["model_mm"].as_f64()).any(|mm| !outside_of(mm));
            let mut shown: Vec<String> = Vec::new();
            for (k, size) in sizes.iter().enumerate() {
                let Some(mm) = size["model_mm"].as_f64() else { continue };
                let label = tr!("ui.print_rows.use", size = &len(mm)).to_string();
                if (any_inside && outside_of(mm)) || shown.contains(&label) {
                    continue;
                }
                shown.push(label.clone());
                if outside_of(mm) {
                    if outside(ui, Some(k), Some(mm), label) {
                        accept(Some(k), true);
                    }
                } else if ui_kit::button(ui, label, ui_kit::Button::Enabled(true)).clicked() {
                    accept(Some(k), false);
                }
            }
        }
        _ => {
            if let Some(m) = model {
                let text =
                    if status == "matched" { tr!("ui.print_rows.model_ok", model = &len(m)) } else { tr!("ui.print_rows.model", model = &len(m)) };
                ui_kit::text(ui, &text, ui_kit::Text::Inline);
            }
            if ui_kit::button(ui, tr!("ui.print_rows.accept"), ui_kit::Button::Enabled(true)).clicked() {
                accept(None, false);
            }
        }
    }
    if row["state"].as_str() == Some("waiting") && ui_kit::button(ui, tr!("ui.print_rows.leave_off"), ui_kit::Button::Small).clicked() {
        *ask = Some(Ask::LeaveOff { plane, number });
    }
}

fn run_ask(app: &mut SolveApp, card: &mut Card, ask: Ask) {
    let reply = match ask {
        Ask::ReadPrint => {
            // The part's approved print where ProShop keeps it; a person picks only when none
            // was found or two could be it (George, 2026-12-21).
            if let Some(answer) = start_find(app) {
                found(app, card, answer);
            }
            return;
        }
        Ask::ReadChoice(path) => {
            card.choices.clear();
            card.choices_why.clear();
            start_read(app, path, None);
            return;
        }
        Ask::ReadOther => {
            app.pick_file(tr!("ui.print_rows.read"), &["pdf"], |app, path| {
                if let Some(path) = path {
                    start_read(app, path, None);
                }
            });
            return;
        }
        Ask::ReadScan => {
            // The PDF, then (next frame, once this dialog has closed) its spans file.
            app.pick_file(tr!("ui.print_rows.read_scan_button"), &["pdf"], |_app, path| {
                if let Some(path) = path {
                    SPANS_FOR.with(|c| *c.borrow_mut() = Some(path));
                }
            });
            return;
        }
        Ask::SpansFor(pdf) => {
            app.pick_file(tr!("ui.print_rows.spans_file"), &["json"], move |app, spans| {
                if let Some(spans) = spans {
                    start_read(app, pdf.clone(), Some(spans));
                }
            });
            return;
        }
        Ask::ShowPrint { plane } => {
            let document = app.session.document_id.clone();
            app.pick_file(tr!("ui.print_rows.show_print"), &["pdf"], move |_app, path| {
                if let Some(path) = path {
                    PDFS.with(|c| c.borrow_mut().insert((document, plane), path));
                    // Read its pictures afresh.
                    CARD.with(|c| {
                        if let Some(card) = c.borrow_mut().as_mut() {
                            card.pages.retain(|(p, _), _| *p != plane);
                            card.pictures.retain(|(p, _), _| *p != plane);
                        }
                    });
                }
            });
            return;
        }
        Ask::TaggedCopy { plane } => {
            let document = app.session.document_id.clone();
            match PDFS.with(|c| c.borrow().get(&(document.clone(), plane)).cloned()) {
                Some(pdf) => save_tagged(app, plane, pdf),
                // The PDF, then (next frame, once this dialog has closed) where the copy goes.
                None => app.pick_file(tr!("ui.print_rows.tagged_pick"), &["pdf"], move |_app, path| {
                    if let Some(path) = path {
                        PDFS.with(|c| c.borrow_mut().insert((document, plane), path.clone()));
                        TAGGED_FOR.with(|c| *c.borrow_mut() = Some((plane, path)));
                    }
                }),
            }
            return;
        }
        Ask::ViewPrint { plane } => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                if crate::manufacture_print_view::viewing(app) == Some(plane) {
                    crate::manufacture_print_view::close_view();
                    return;
                }
                let document = app.session.document_id.clone();
                let print =
                    card.reply.as_ref().ok().and_then(|r| r["prints"].as_array().and_then(|p| p.iter().find(|p| p["plane"] == plane)).cloned());
                let sha = print.as_ref().and_then(|p| p["sha256"].as_str()).unwrap_or_default().to_owned();
                // The first page a row is on.
                let page = print
                    .as_ref()
                    .and_then(|p| p["rows"].as_array().and_then(|r| r.iter().filter_map(|r| r["page"].as_u64()).min()))
                    .and_then(|p| u32::try_from(p).ok())
                    .unwrap_or(1);
                match PDFS.with(|c| c.borrow().get(&(document.clone(), plane)).cloned()) {
                    Some(pdf) => crate::manufacture_print_view::open_view(app, plane, pdf, sha, page),
                    None => app.pick_file(tr!("ui.print_rows.view_pick"), &["pdf"], move |app, path| {
                        if let Some(path) = path {
                            PDFS.with(|c| c.borrow_mut().insert((document, plane), path.clone()));
                            crate::manufacture_print_view::open_view(app, plane, path, sha, page);
                        }
                    }),
                }
            }
            #[cfg(target_arch = "wasm32")]
            let _ = plane;
            return;
        }
        Ask::TaggedSave { plane, pdf } => {
            save_tagged(app, plane, pdf);
            return;
        }
        Ask::PointCancel => {
            card.pointing = None;
            app.set_localized_status(tr!("ui.print_rows.point_cancelled").to_string(), false);
            return;
        }
        Ask::PointAt { plane, number } => {
            // A face already picked is the one; else the next one clicked.
            match selected_face(app) {
                Some(face) => point_at(app, card, plane, number, face),
                None => {
                    card.pointing = Some((plane, number));
                    app.set_localized_status(tr!("ui.print_rows.point_click").to_string(), false);
                }
            }
            return;
        }
        Ask::Accept { plane, row } => app.run(ACCEPT, json!({"plane": plane, "rows": [row]})),
        Ask::AcceptAll { plane } => app.run(ACCEPT, json!({"plane": plane, "confirmed": true})),
        Ask::LeaveOff { plane, number } => app.run(LEAVE_OFF, json!({"plane": plane, "rows": [number]})),
        Ask::ZeroMove { plane } => app.run(ZERO_MOVE, json!({"plane": plane})),
    };
    match reply {
        Err(e) => app.set_status(e, true),
        Ok(v) if v.get("moved_mm").is_some() => {
            // How far the part moved, in the design's units, and which bodies stayed put.
            let unit = crate::length_input::unit(&app.session.doc).to_string();
            let moved: Vec<String> = ["X", "Y", "Z"]
                .iter()
                .zip(v["moved_mm"].as_array().into_iter().flatten())
                .filter_map(|(axis, mm)| mm.as_f64().filter(|mm| mm.abs() > 0.0).map(|mm| format!("{axis} {}", format_length(mm, &unit, PLACES))))
                .collect();
            let mut text = tr!("ui.print_rows.zero_moved", by = &moved.join(", ")).to_string();
            let left: Vec<&str> = v["left_in_place"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !left.is_empty() {
                text = format!("{text} {}", tr!("ui.print_rows.zero_left", bodies = &left.join(", ")));
            }
            let setups: Vec<&str> = v["setups"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !setups.is_empty() {
                text = format!("{text} {}", tr!("ui.print_rows.zero_setups", setups = &setups.join(", ")));
            }
            let words = |key: &str| -> Vec<String> { v[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect() };
            let (setups_left, shared) = (words("setups_left"), words("shared"));
            if !setups_left.is_empty() {
                text = format!("{text} {}", tr!("ui.print_rows.zero_setups_left", setups = &setups_left.join(", ")));
            }
            if !shared.is_empty() {
                text = format!("{text} {}", tr!("ui.print_rows.zero_shared", bodies = &shared.join(", ")));
            }
            app.set_status(text, !left.is_empty() || !setups.is_empty() || !shared.is_empty());
        }
        Ok(v) => {
            // A row that stayed as it was says why, in the status line; else a row kept as an
            // OK'd note says so (it is a note, not a dimension).
            if let Some(left) = v["left"].as_array().and_then(|l| l.first()) {
                let text = tr!("ui.print_rows.not_done", number = &left["number"].to_string(), why = left["why"].as_str().unwrap_or_default());
                app.set_status(text, true);
            } else if let Some(kept) = v["accepted"].as_array().into_iter().flatten().find(|r| r["kept_as_note"].is_string()) {
                let text =
                    tr!("ui.print_rows.kept_as_note", number = &kept["number"].to_string(), why = kept["kept_as_note"].as_str().unwrap_or_default());
                app.set_status(text, true);
            }
        }
    }
    card.read = u64::MAX;
    refresh(app, card);
}

/// The name the save window starts with for a tagged copy of `pdf`: `<name>_Tagged.pdf` in the
/// print's folder, or in the part's folder when the print is in its Approved_Prints (a copy never
/// goes there).
fn tagged_name(pdf: &str) -> String {
    let path = std::path::Path::new(pdf);
    let stem = path.file_stem().map_or_else(|| "print".to_owned(), |s| s.to_string_lossy().into_owned());
    let name = format!("{stem}_Tagged.pdf");
    #[cfg(not(target_arch = "wasm32"))]
    let folder = path.ancestors().skip(1).find(|f| !solidcraft_engine::cmd::in_approved_folder(&f.to_string_lossy()));
    #[cfg(target_arch = "wasm32")]
    let folder: Option<&std::path::Path> = None;
    match folder.filter(|f| !f.as_os_str().is_empty()) {
        Some(folder) => folder.join(name).to_string_lossy().into_owned(),
        None => name,
    }
}

/// Asks where the tagged copy of `pdf` goes ([`tagged_name`] to start with) and writes it, on a
/// worker thread on the desktop; a file already there is refused, never replaced.
fn save_tagged(app: &mut SolveApp, plane: u64, pdf: String) {
    app.pick_save(&tagged_name(&pdf), &["pdf"], move |app, out| {
        let Some(out) = out else { return };
        #[cfg(not(target_arch = "wasm32"))]
        write_tagged(app, plane, &pdf, &out);
        #[cfg(target_arch = "wasm32")]
        if let Err(e) = app.run(TAGGED, json!({"plane": plane, "pdf": pdf, "out": out})) {
            app.set_status(e, true);
        }
    });
}

/// Starts writing the tagged copy on a worker; [`finish_tagged`] says how it went.
#[cfg(not(target_arch = "wasm32"))]
fn write_tagged(app: &mut SolveApp, plane: u64, pdf: &str, out: &str) {
    if TAGGING.with(|t| t.borrow().is_some()) {
        app.set_localized_status(tr!("ui.print_rows.tagged_busy").to_string(), true);
        return;
    }
    let job = match solidcraft_engine::cmd::print_tagged_job(&app.session, plane, pdf, out) {
        Ok(job) => job,
        Err(e) => return app.set_status(e.to_string(), true),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new().name("print-tagged".into()).spawn(move || {
        let made = job.write().map(|made| (made.file, made.drawn as u64, made.skipped.len()));
        let _ = tx.send(made.map_err(|e| e.to_string()));
    });
    match started {
        Ok(_) => {
            app.set_localized_status(tr!("ui.print_rows.tagged_writing").to_string(), false);
            TAGGING.with(|t| *t.borrow_mut() = Some(rx));
        }
        Err(e) => app.set_status(e.to_string(), true),
    }
}

/// Says how the tagged copy went once its worker is done (asked again shortly until then).
#[cfg(not(target_arch = "wasm32"))]
fn finish_tagged(app: &mut SolveApp, ctx: &egui::Context) {
    use std::sync::mpsc::TryRecvError;
    let Some(answer) = TAGGING.with(|t| t.borrow().as_ref().map(std::sync::mpsc::Receiver::try_recv)) else { return };
    if matches!(answer, Err(TryRecvError::Empty)) {
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        return;
    }
    TAGGING.with(|t| *t.borrow_mut() = None);
    match answer {
        Ok(Ok((out, drawn, skipped))) => {
            let file = std::path::Path::new(&out).file_name().map_or_else(|| out.clone(), |f| f.to_string_lossy().into_owned());
            app.set_status(tr!("ui.print_rows.tagged_done", file = &file, count = &drawn.to_string()).to_string(), skipped > 0);
        }
        Ok(Err(e)) => app.set_status(e, true),
        Err(_) => app.set_localized_status(tr!("ui.print_rows.tagged_failed").to_string(), true),
    }
}

/// The face picked on the model, if one is.
fn selected_face(app: &SolveApp) -> Option<(String, usize)> {
    app.session.selection.iter().find_map(|s| match s {
        Sel::Face { body, index, .. } => Some((body.clone(), *index)),
        _ => None,
    })
}

/// Moves row `number`'s note onto `face` and says so in the status line.
fn point_at(app: &mut SolveApp, card: &mut Card, plane: u64, number: u64, (body, index): (String, usize)) {
    match app.run(NOTE_FACE, json!({"plane": plane, "row": number, "face": {"body": &body, "index": index}})) {
        Ok(_) => {
            let text = tr!("ui.print_rows.pointed", number = &number.to_string(), face = &index.to_string(), body = &body);
            app.set_localized_status(text.to_string(), false);
        }
        Err(e) => app.set_status(e, true),
    }
    card.read = u64::MAX;
    refresh(app, card);
}

/// Reads the print at `path` onto the model (a scan with its `spans` file) and says what came of
/// it in the status line; the card reads the list again on the next frame (the design changed).
fn read_print(app: &mut SolveApp, path: &str, spans: Option<&str>) {
    let mut params = json!({ "path": path });
    if let Some(spans) = spans {
        params["scan_spans"] = json!(spans);
    }
    match app.run(READ, params) {
        Err(e) => app.set_status(e, true),
        Ok(v) => {
            if let Some(plane) = v["plane"].as_u64() {
                let document = app.session.document_id.clone();
                PDFS.with(|c| c.borrow_mut().insert((document, plane), path.to_owned()));
                CARD.with(|c| {
                    if let Some(card) = c.borrow_mut().as_mut() {
                        card.pages.retain(|(p, _), _| *p != plane);
                        card.pictures.retain(|(p, _), _| *p != plane);
                    }
                });
            }
            let mut text = tr!(
                "ui.print_rows.read_done",
                file = v["file"].as_str().unwrap_or_default(),
                count = &v["callouts_read"].to_string(),
                waiting = &v["notes"].to_string()
            )
            .to_string();
            if v["scan_pages"].as_array().is_some_and(|p| !p.is_empty()) {
                text.push(' ');
                text.push_str(tr!("ui.print_rows.read_scan"));
            }
            // The text carries the file's name: shown as built.
            app.set_localized_status(text, false);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// A scan row's piece of the picture, cut from the print's PDF (read once per page) the first
/// time it is asked for; `None` while the PDF is not known.
fn row_picture(
    ctx: &egui::Context,
    pages: &mut HashMap<(u64, u32), Result<Vec<PagePicture>, String>>,
    pictures: &mut HashMap<(u64, u64), Result<egui::TextureHandle, String>>,
    plane: u64,
    sha: &str,
    pdf: Option<&str>,
    row: &Value,
) -> Option<Result<egui::TextureHandle, String>> {
    let number = row["number"].as_u64()?;
    if let Some(found) = pictures.get(&(plane, number)) {
        return Some(found.clone());
    }
    let crop = &row["crop"];
    if crop.is_null() {
        return None;
    }
    let path = pdf?;
    let page = row["page"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(1);
    let made = (|| {
        let all = pages.entry((plane, page)).or_insert_with(|| page_pictures_of(path, sha, page)).as_ref().map_err(Clone::clone)?;
        let wanted = crop["picture"].as_u64().unwrap_or(0);
        let picture = all.iter().find(|p| u64::from(p.picture) == wanted).ok_or_else(|| tr!("ui.print_rows.no_such_picture").to_string())?;
        let rect: Vec<f64> = crop["rect_px"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        let [x0, y0, x1, y1] = rect[..] else { return Err(tr!("ui.print_rows.no_such_picture").to_string()) };
        let png = solidcraft_engine::io::print_crop::crop_png(picture, [x0, y0, x1, y1])?;
        let rgba = image::load_from_memory(&png).map_err(|e| e.to_string())?.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        Ok(ctx.load_texture(format!("print_rows:{plane}:{number}"), image, egui::TextureOptions::LINEAR))
    })();
    pictures.insert((plane, number), made.clone());
    Some(made)
}

#[cfg(not(target_arch = "wasm32"))]
/// The pictures on `page` of the PDF at `path`, once its SHA-256 is the one read (`sha`).
fn page_pictures_of(path: &str, sha: &str, page: u32) -> Result<Vec<PagePicture>, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    // With no fingerprint there is no telling this PDF is the one read: no picture.
    if sha.is_empty() {
        return Err(tr!("ui.print_rows.no_fingerprint").to_string());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_PRINT_BYTES + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PRINT_BYTES {
        return Err(tr!("ui.print_rows.too_big", size = &(MAX_PRINT_BYTES >> 20).to_string()).to_string());
    }
    let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if got != sha {
        return Err(tr!("ui.print_rows.other_pdf").to_string());
    }
    solidcraft_engine::io::print_read::page_pictures(&bytes, page).map_err(|e| e.to_string())
}

/// The browser build reads no PDF pictures.
#[cfg(target_arch = "wasm32")]
fn row_picture(
    _ctx: &egui::Context,
    _pages: &mut HashMap<(u64, u32), Result<Vec<PagePicture>, String>>,
    _pictures: &mut HashMap<(u64, u64), Result<egui::TextureHandle, String>>,
    _plane: u64,
    _sha: &str,
    _pdf: Option<&str>,
    _row: &Value,
) -> Option<Result<egui::TextureHandle, String>> {
    None
}

#[cfg(test)]
#[path = "manufacture_print_rows_tests.rs"]
mod tests;
