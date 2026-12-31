//! The Manufacture tab's INSPECT > Print Callouts panel (cam-plan "Print callouts onto the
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
use solidcraft_engine::cmd::print_progress::{PrintProgress, PrintStep};
use solidcraft_kernel::api::record::Vec3;

use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, ui_kit};

#[path = "manufacture_print_list.rs"]
mod list;
pub(crate) use list::{state_colour, tag_colour};

/// The ribbon command this file answers.
pub const PRINT_ROWS: &str = "print.rows";
const ACCEPT: &str = "print.accept";
const LEAVE_OFF: &str = "print.leave_off";
const COUNT_IN: &str = "print.count_in";
pub(crate) const MOVE_WORDS: &str = "print.move_words";
const ZERO_MOVE: &str = "print.zero_move";
const READ: &str = "print.read";
const NOTE_FACE: &str = "print.note_face";
const PLACES_SAID: &str = "print.places";
const MEASURE_FACES: &str = "print.measure_faces";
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
    /// Typed number of places per (plane, balloon), of a TYP with no number.
    counts: HashMap<(u64, u64), String>,
    /// The place of a 4X callout picked by its sub-number: (plane, balloon) and the sub-number.
    place: Option<((u64, u64), u64)>,
    /// The print the list shows when there is more than one (its plane).
    print: Option<u64>,
    /// Which rows the list shows.
    filter: list::Filter,
    /// The (plane, balloon) whose rest shows under its line.
    open: Option<(u64, u64)>,
    /// The row whose sizes outside the print's limits are unfolded.
    outside_shown: Option<(u64, u64)>,
    /// The row under the pointer in the list: its tag is lit on the print.
    row: Option<(u64, u64)>,
    /// Whether the panel drew the list this frame (a folded panel lights nothing).
    drawn: bool,
    /// The faces of the row under the pointer last frame.
    hovered: Vec<Sel>,
    /// The faces of the open row.
    selected: Vec<Sel>,
    /// Each print's page pictures, read from its PDF once, by (plane, page).
    pages: HashMap<(u64, u32), Result<Vec<PagePicture>, String>>,
    /// Each scan row's picture, by (plane, balloon).
    pictures: HashMap<(u64, u64), Result<egui::TextureHandle, String>>,
    /// "Point at face" pressed for (plane, balloon): the next face clicked on the model is the one.
    pointing: Option<(u64, u64)>,
    /// The faces being picked to measure a row between.
    measuring: Option<Measuring>,
    /// The prints Read print found but could not settle on, and why: a person picks one.
    choices: Vec<String>,
    choices_why: String,
    /// The print Read print took (its PDF) though a newer one may be in a folder that wasn't seen,
    /// and the words that say so: on the card until another print is read.
    unsure: Option<(String, String)>,
    /// The row lit from the print view last frame (its tag under the pointer), outlined here.
    linked: Option<(u64, u64)>,
    /// A row whose tag was clicked on the print: the list scrolls to it once.
    scroll_to: Option<(u64, u64)>,
}

/// A row being measured off what a person picks: the faces and edges so far, of `need`.
struct Measuring {
    key: (u64, u64),
    need: usize,
    picked: Vec<Picked>,
}

/// A face or an edge of a body, by its number.
#[derive(Clone, PartialEq)]
enum Picked {
    Face(String, usize),
    Edge(String, usize),
}

impl Picked {
    fn sel(&self) -> Sel {
        let point = Vec3::new(0.0, 0.0, 0.0);
        match self.clone() {
            Self::Face(body, index) => Sel::Face { body, index, point },
            Self::Edge(body, index) => Sel::Edge { body, index, point },
        }
    }
}

/// What the worker looking for the approved print answers: the print to read, else the prints to
/// pick from, and why.
type Found = Result<(Option<String>, Vec<String>, Option<String>), String>;

thread_local! {
    /// The print whose PDF is being looked for only to show it, not to read it.
    #[cfg(not(target_arch = "wasm32"))]
    static SHOW_FOUND: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// The print whose last PDF was another one's: the next is picked by hand.
    #[cfg(not(target_arch = "wasm32"))]
    static WRONG_PDF: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
    /// What the print's window lists while the card is closed, as last read.
    #[cfg(not(target_arch = "wasm32"))]
    static ALONE: RefCell<Option<(String, u64, Vec<Value>)>> = const { RefCell::new(None) };
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// Where each print's PDF was read from, by (design, plane): scan rows' pictures are cut from it.
    static PDFS: RefCell<HashMap<(String, u64), String>> = RefCell::new(HashMap::new());
    /// A scanned print picked, waiting for its spans file to be picked.
    static SPANS_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    /// A print picked for a tagged copy, waiting for where the copy goes: its plane and PDF.
    static TAGGED_FOR: RefCell<Option<(u64, String)>> = const { RefCell::new(None) };
    /// The print work running beside the window, for the box that says what it is doing.
    static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
    /// A print being read on a worker thread (so the window keeps drawing).
    #[cfg(not(target_arch = "wasm32"))]
    static READING: RefCell<Option<Reading>> = const { RefCell::new(None) };
    /// A print just read, or that couldn't be: its PDF and the plane it went on. The card is out
    /// of its slot while it is worked on, so it takes this up itself ([`take_up_read`]).
    static JUST_READ: RefCell<Option<(String, Option<u64>)>> = const { RefCell::new(None) };
    /// The unit a person asked the print being read to be read in (its PDF, `in` or `mm`).
    static READ_IN: RefCell<Option<(String, &'static str)>> = const { RefCell::new(None) };
    /// A tagged copy being written on a worker: its file, how many tags it has and how many were
    /// left out.
    #[cfg(not(target_arch = "wasm32"))]
    static TAGGING: RefCell<Option<std::sync::mpsc::Receiver<Result<(String, u64, usize), String>>>> = const { RefCell::new(None) };
    /// The approved print being looked for on a worker thread (a share can be slow to list), for
    /// the design it was asked on.
    #[cfg(not(target_arch = "wasm32"))]
    static FINDING: RefCell<Option<(String, std::sync::mpsc::Receiver<Found>)>> = const { RefCell::new(None) };
}

/// A print being read on a worker: the design it is for, its PDF, its spans file, and the
/// worker's answer.
#[cfg(not(target_arch = "wasm32"))]
struct Reading {
    document: String,
    path: String,
    spans: Option<String>,
    done: std::sync::mpsc::Receiver<Result<(), String>>,
}

/// Print work running on a worker thread: the step it is on, and how long it has been going.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Work {
    progress: std::sync::Arc<PrintProgress>,
    #[cfg(not(target_arch = "wasm32"))]
    started: std::time::Instant,
}

/// Starts the box that says what is being done to a print (the wheel, the step, the seconds so
/// far, Stop). The worker runs inside the returned progress' `run`, and says its steps with
/// `solidcraft_engine::cmd::print_progress::step`. Work that follows on from work still showing
/// (reading a print just found) keeps counting the same seconds. [`end_work`] takes the box away.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn start_work(first: PrintStep) -> std::sync::Arc<PrintProgress> {
    let progress = PrintProgress::new(first);
    WORK.with(|w| {
        let mut w = w.borrow_mut();
        #[cfg(not(target_arch = "wasm32"))]
        let started = w.as_ref().map_or_else(std::time::Instant::now, |was| was.started);
        *w = Some(Work {
            progress: std::sync::Arc::clone(&progress),
            #[cfg(not(target_arch = "wasm32"))]
            started,
        });
    });
    progress
}

/// Takes the box away: the work is done.
pub(crate) fn end_work() {
    WORK.with(|w| *w.borrow_mut() = None);
}

/// [`end_work`] for work whose answer is waited for: whether Stop was pressed, then said in the
/// status line. A failed answer after that is Stop's and is not shown as an error.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn end_work_stopped(app: &mut SolveApp) -> bool {
    let stopped = WORK.with(|w| w.borrow_mut().take()).is_some_and(|w| w.progress.stopped());
    if stopped {
        app.set_localized_status(tr!("ui.print_rows.work_stopped").to_string(), false);
    }
    stopped
}

/// Whether print work is running.
pub(crate) fn working() -> bool {
    WORK.with(|w| w.borrow().is_some())
}

/// Stop pressed: the work is told, and its answer is not waited for (a folder on the server that
/// never answers must not hold the panel). A tagged copy is waited for, since its file may be
/// written already.
pub(crate) fn stop_work(app: &mut SolveApp) {
    WORK.with(|w| {
        if let Some(work) = w.borrow().as_ref() {
            work.progress.stop();
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !(finding() || reading()) {
            return;
        }
        FINDING.with(|f| *f.borrow_mut() = None);
        READING.with(|r| *r.borrow_mut() = None);
    }
    READ_IN.with(|r| r.borrow_mut().take());
    end_work();
    app.set_localized_status(tr!("ui.print_rows.work_stopped").to_string(), false);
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
    let progress = start_work(PrintStep::Finding { done: 0, total: 0 });
    let started = std::thread::Builder::new().name("print-find".into()).spawn(move || {
        let _ = tx.send(progress.run(sent));
    });
    if started.is_ok() {
        FINDING.with(|f| *f.borrow_mut() = Some((app.session.document_id.clone(), rx)));
        return None;
    }
    end_work();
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
    let answer = done.as_ref()?.0 == app.session.document_id;
    if !answer {
        end_work();
    }
    done.filter(|_| answer).map(|(_, answer)| answer)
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
    card.unsure = None;
    // One found is read on under the same box; else the looking is over.
    if !matches!(answer, Ok((Some(_), ..))) {
        end_work();
    }
    match answer {
        Ok((Some(path), _, why)) => {
            card.unsure = why.map(|why| (path.clone(), why));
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
        // Matched to the model there too, on a copy: a big part takes a while to match.
        let units = READ_IN.with(|r| r.borrow().as_ref().filter(|(of, _)| *of == path).map(|(_, units)| *units));
        let copy = app.session.scratch();
        let progress = start_work(PrintStep::Opening);
        let started = std::thread::Builder::new().name("print-read".into()).spawn(move || {
            let _ = tx.send(progress.run(|| solidcraft_engine::cmd::print_read_ahead_for(copy, &p, sp.as_deref(), units)));
        });
        if started.is_ok() {
            READING.with(|r| *r.borrow_mut() = Some(Reading { document: app.session.document_id.clone(), path, spans, done: rx }));
            return;
        }
        end_work();
    }
    read_print(app, &path, spans.as_deref());
}

/// Where the PDF of the print on `plane` was read from, when known.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn print_pdf(app: &SolveApp, plane: u64) -> Option<String> {
    PDFS.with(|c| c.borrow().get(&(app.session.document_id.clone(), plane)).cloned())
}

/// Remember the PDF a person picked for the print on `plane`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn keep_print_pdf(app: &SolveApp, plane: u64, path: String) {
    PDFS.with(|c| c.borrow_mut().insert((app.session.document_id.clone(), plane), path));
}

/// The (plane, balloon) under the pointer in the list or on the print beside it.
pub(crate) fn row_under_pointer(app: &SolveApp) -> Option<(u64, u64)> {
    CARD.with(|c| c.borrow().as_ref().filter(|k| k.document == app.session.document_id).and_then(|k| k.row.or(k.linked)))
}

/// Whether the list waits for a face of the model: a note to move, or a size to measure.
pub(crate) fn pointing(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| k.document == app.session.document_id && (k.pointing.is_some() || k.measuring.is_some())))
}

/// The (plane, balloon) whose line is open in the list.
pub(crate) fn row_open(app: &SolveApp) -> Option<(u64, u64)> {
    CARD.with(|c| c.borrow().as_ref().filter(|k| k.document == app.session.document_id).and_then(|k| k.open))
}

/// The place picked of a callout with several: its callout and sub-number.
pub(crate) fn place_open(app: &SolveApp) -> Option<((u64, u64), u32)> {
    let place = CARD.with(|c| c.borrow().as_ref().filter(|k| k.document == app.session.document_id).and_then(|k| k.place));
    place.and_then(|(row, sub)| Some((row, u32::try_from(sub).ok()?)))
}

/// Reads a print in the unit a person picked.
fn read_in(app: &mut SolveApp, path: String, units: &'static str) {
    if !reading() {
        READ_IN.with(|r| *r.borrow_mut() = Some((path.clone(), units)));
        start_read(app, path, None);
    }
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
        let answer = match r.as_ref().map(|reading| reading.done.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return None,
            Some(Ok(answer)) => answer,
            Some(Err(TryRecvError::Disconnected)) => Err("the print could not be read".to_owned()),
        };
        r.take().map(|reading| (reading, answer))
    });
    if done.is_some() {
        end_work();
    }
    match done {
        // Another design was opened meanwhile: the print was not read for this one.
        Some((of, _)) if of.document != app.session.document_id => {
            READ_IN.with(|r| r.borrow_mut().take());
        }
        Some((of, Ok(()))) => {
            let known: Vec<u64> = app.session.doc.manufacture.prints.iter().map(|p| p.plane).collect();
            // Read again, one a person took off the part stays off.
            if let Some(plane) = read_print(app, &of.path, of.spans.as_deref()).filter(|plane| !known.contains(plane)) {
                crate::manufacture_print_on_part::just_read(app, plane);
            }
        }
        Some((of, Err(e))) => {
            JUST_READ.with(|r| *r.borrow_mut() = Some((of.path, None)));
            // The unit asked for was for this reading only.
            READ_IN.with(|r| r.borrow_mut().take());
            app.set_status(e, true);
        }
        None if reading() => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
        None => {}
    }
}

/// Whether `id` is this file's command.
pub fn handles(id: &str) -> bool {
    id == PRINT_ROWS
}

/// A ribbon click: opens the card, or closes it when open. Open behind another tab, it comes to the
/// front instead.
pub fn start(app: &mut SolveApp, _id: &str) {
    if open(app) {
        if crate::panel_runtime::bring_to_front(app, "print-callouts") {
            return;
        }
        close(app);
        return;
    }
    let mut card = Card {
        document: app.session.document_id.clone(),
        read: u64::MAX,
        reply: Ok(Value::Null),
        typed: HashMap::new(),
        print: None,
        filter: list::Filter::default(),
        open: None,
        outside_shown: None,
        row: None,
        drawn: false,
        hovered: Vec::new(),
        selected: Vec::new(),
        pages: HashMap::new(),
        pictures: HashMap::new(),
        pointing: None,
        measuring: None,
        counts: HashMap::new(),
        place: None,
        choices: Vec::new(),
        choices_why: String::new(),
        unsure: None,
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
                let waiting = p.rows.iter().filter(|r| !r.accepted && !r.left_off && !r.general_note() && noted(r)).count();
                Some((planes, main.name.clone(), !main.hidden, ok, waiting))
            })
            .collect()
    };
    let mut toggle: Option<(Vec<u64>, bool)> = None;
    let mut card = false;
    #[cfg(not(target_arch = "wasm32"))]
    let (mut view, mut stop) = (None, None);
    let several = prints.len() > 1;
    let summary = prints.first().map_or_else(|| tr!("ui.cam.print_none_short").to_string(), |p| p.1.clone());
    if crate::manufacture_rows::fold(ui, "cam_print", Some("measure"), tr!("ui.cam.print"), &summary, false) {
        if prints.is_empty() {
            ui_kit::text(ui, tr!("ui.cam.print_none"), ui_kit::Text::Note("cam_print_none"));
        }
        for (n, (planes, name, shown, ok, waiting)) in prints.iter().enumerate() {
            ui.push_id(("cam_print", n), |ui| {
                if several {
                    ui_kit::text(ui, name, ui_kit::Text::Inline);
                }
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(plane) = planes.first() {
                    let viewing = crate::manufacture_print_view::viewing(app) == Some(*plane);
                    let label = if viewing { tr!("ui.print_rows.view_hide") } else { tr!("ui.print_rows.view") };
                    let button = ui_kit::icon_label_button(ui, label, "drawing_print", viewing || !working(), false);
                    if button.backing_on_hover_text(tr!("ui.cam.print_view_tip")).clicked() {
                        view = Some(*plane);
                    }
                }
                // Looked for from here with the list closed: said here, with its Stop.
                #[cfg(not(target_arch = "wasm32"))]
                if SHOW_FOUND.with(std::cell::Cell::get).is_some_and(|p| planes.first() == Some(&p)) {
                    list::work(ui, &mut stop);
                }
                let mut on = *shown;
                if ui_kit::checkbox(ui, tr!("ui.cam.print_on_part"), &mut on).backing_on_hover_text(tr!("ui.cam.print_show_tip")).changed() {
                    toggle = Some((planes.clone(), !on));
                }
                let counts = tr!("ui.cam.print_counts", ok = &ok.to_string(), waiting = &waiting.to_string());
                ui_kit::text(ui, &counts, ui_kit::Text::Inline);
            });
        }
        if ui_kit::icon_label_button(ui, tr!("cmd.print_rows"), "measure", true, false).clicked() {
            card = true;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(plane) = view {
            view_print(app, plane);
        }
        if stop.is_some() {
            stop_work(app);
        }
    }
    if let Some((planes, hidden)) = toggle {
        // The print's planes together: one undo step, all or none (Vera).
        let steps: Vec<(&str, Value)> =
            planes.iter().map(|plane| ("annotation.plane.edit", json!({"plane": plane, "set": {"hidden": hidden}}))).collect();
        if let Err(e) = app.run_as_one(&steps) {
            app.set_status(e, true);
        }
    }
    if card && !crate::panel_runtime::bring_to_front(app, "print-callouts") && !open(app) {
        start(app, PRINT_ROWS);
    }
}

/// A print's PDF that couldn't be shown is let go of: the next time it is picked by hand.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn forget_pdf(key: (String, u64)) {
    PDFS.with(|c| c.borrow_mut().remove(&key));
    WRONG_PDF.with(|w| *w.borrow_mut() = Some(key));
}

/// Shows the print on `plane` in its window, or closes it. A PDF not known yet is looked for where
/// ProShop keeps the part's prints, and picked by hand when it isn't there.
#[cfg(not(target_arch = "wasm32"))]
fn view_print(app: &mut SolveApp, plane: u64) {
    let key = (app.session.document_id.clone(), plane);
    if crate::manufacture_print_view::viewing(app) == Some(plane) {
        if crate::manufacture_print_view::error().is_some() {
            forget_pdf(key);
        }
        crate::manufacture_print_view::close_view();
        return;
    }
    if let Some(pdf) = PDFS.with(|c| c.borrow().get(&key).cloned()) {
        open_print(app, plane, pdf);
    } else if WRONG_PDF.with(|w| w.borrow().as_ref() == Some(&key)) {
        show_found(app, plane, Ok((None, Vec::new(), None)));
    } else if !working() {
        SHOW_FOUND.with(|f| f.set(Some(plane)));
        if let Some(answer) = start_find(app) {
            SHOW_FOUND.with(|f| f.set(None));
            show_found(app, plane, answer);
        }
    }
}

/// Opens the print's window on the first page a callout is on.
#[cfg(not(target_arch = "wasm32"))]
fn open_print(app: &SolveApp, plane: u64, pdf: String) {
    let Some(print) = app.session.doc.manufacture.prints.iter().find(|p| p.plane == plane) else { return };
    let page = print.rows.iter().filter_map(|r| r.page).min().unwrap_or(1);
    crate::manufacture_print_view::open_view(app, plane, pdf, print.sha256.clone().unwrap_or_default(), page);
}

/// The PDF looked for to show a print: the one with the name it was read under, else picked.
#[cfg(not(target_arch = "wasm32"))]
fn show_found(app: &mut SolveApp, plane: u64, answer: Found) {
    let file = app.session.doc.manufacture.prints.iter().find(|p| p.plane == plane).map(|p| p.file.clone()).unwrap_or_default();
    let named = |path: &String| path.rsplit(['/', '\\']).next().is_some_and(|name| !file.is_empty() && name.eq_ignore_ascii_case(&file));
    let known = answer.ok().and_then(|(path, choices, _)| path.into_iter().chain(choices).find(named));
    let key = (app.session.document_id.clone(), plane);
    if let Some(path) = known {
        PDFS.with(|c| c.borrow_mut().insert(key, path.clone()));
        open_print(app, plane, path);
        return;
    }
    app.pick_file(tr!("ui.print_rows.view_pick"), &["pdf"], move |app, path| {
        if let Some(path) = path {
            PDFS.with(|c| c.borrow_mut().insert(key, path.clone()));
            WRONG_PDF.with(|w| *w.borrow_mut() = None);
            open_print(app, plane, path);
        }
    });
}

/// The print's window while the card is closed: opened from the Manufacture panel. A click on a
/// tag opens the card at its row.
#[cfg(not(target_arch = "wasm32"))]
fn view_alone(app: &mut SolveApp, ctx: &egui::Context) {
    if crate::manufacture_print_view::viewing(app).is_none() {
        ALONE.with(|a| *a.borrow_mut() = None);
        return;
    }
    let (document, revision) = (app.session.document_id.clone(), app.session.revision);
    let kept = ALONE.with(|a| a.borrow_mut().take()).filter(|(d, r, _)| *d == document && *r == revision);
    let prints = match kept {
        Some((.., prints)) => prints,
        None => match app.run(PRINT_ROWS, json!({})) {
            Ok(reply) => reply["prints"].as_array().cloned().unwrap_or_default(),
            Err(e) => {
                app.set_status(e.to_string(), true);
                Vec::new()
            }
        },
    };
    let lit = crate::manufacture_print_dims::hovered().map(|(row, _)| row);
    let from_print = crate::manufacture_print_view::show(app, ctx, &prints, lit, None);
    ALONE.with(|a| *a.borrow_mut() = Some((document, revision, prints)));
    if from_print.sized.is_some() {
        app.preferences.cam_print_window = from_print.sized;
    }
    if let Some(row) = from_print.clicked {
        start(app, PRINT_ROWS);
        CARD.with(|c| {
            if let Some(card) = c.borrow_mut().as_mut() {
                card.print = Some(row.0);
                card.scroll_to = Some(row);
            }
        });
        ctx.request_repaint();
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
    CARD.with(|c| {
        c.borrow()
            .as_ref()
            .is_some_and(|k| k.document == app.session.document_id && !(k.hovered.is_empty() && k.selected.is_empty() && k.measuring.is_none()))
    })
}

/// The faces of the row under the pointer, else of the open one: it stays lit, so a person knows
/// what to look for (George, 2026-12-24).
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    CARD.with(|c| {
        c.borrow().as_ref().filter(|k| k.document == app.session.document_id && k.read == app.session.revision).map_or_else(Vec::new, |k| {
            match &k.measuring {
                // While faces are being picked, the ones picked so far and nothing else.
                Some(m) => m.picked.iter().map(Picked::sel).collect(),
                None if k.hovered.is_empty() => k.selected.clone(),
                None => k.hovered.clone(),
            }
        })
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

/// The docked panel's body: the list of the open design's print. It docks, resizes and folds like
/// the Browser and History (George, 2026-12-22: "it cant be resized").
pub(crate) fn panel_content(app: &mut SolveApp, ui: &mut egui::Ui) {
    let Some(mut card) = CARD.with(|c| c.borrow_mut().take()) else { return };
    if card.document == app.session.document_id {
        crate::manufacture_window::side_room(ui, |ui| {
            crate::manufacture_window::in_shop_unit(app, |app| {
                refresh(app, &mut card);
                let drawn = crate::manufacture_label_icons::within(ui, |ui| list::body(app, ui, &mut card));
                if card.selected != drawn.selected {
                    ui.ctx().request_repaint();
                }
                card.hovered = drawn.hovered;
                card.selected = drawn.selected;
                card.row = drawn.row;
                card.drawn = true;
                if let Some(ask) = drawn.ask {
                    run_ask(app, &mut card, ask);
                }
            });
        });
        #[cfg(test)]
        CONTENT.with(|c| c.set(ui.min_rect()));
    }
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

#[cfg(test)]
thread_local! {
    /// What the panel's content took, for the tests.
    pub(super) static CONTENT: std::cell::Cell<egui::Rect> = const { std::cell::Cell::new(egui::Rect::NOTHING) };
}

/// The rest of the open panel's work, once a frame after the panels: a print being read, "Point at
/// face" waiting for its face, and the print shown beside the list.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    // Said with the list closed too: the copy was asked for, and its worker goes on.
    #[cfg(not(target_arch = "wasm32"))]
    {
        finish_tagged(app, ctx);
        if let Some(plane) = SHOW_FOUND.with(std::cell::Cell::get) {
            let answer = finish_find(app, ctx);
            if !finding() {
                SHOW_FOUND.with(|f| f.set(None));
            }
            if let Some(answer) = answer {
                end_work();
                show_found(app, plane, answer);
            }
        }
        if !open(app) {
            crate::manufacture_window::in_shop_unit(app, |app| view_alone(app, ctx));
        }
    }
    let Some(mut card) = CARD.with(|c| c.borrow_mut().take()) else { return };
    if card.document != app.session.document_id {
        // Another design is open: a "Point at face" waiting here is dropped (Vera).
        card.pointing = None;
        card.measuring = None;
        CARD.with(|c| *c.borrow_mut() = Some(card));
        return;
    }
    crate::manufacture_window::in_shop_unit(app, |app| tick(app, ctx, &mut card));
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

/// What a click in the card asks for, run after the card is drawn.
enum Ask {
    /// Stop pressed in the box saying what is being done to a print.
    Stop,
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
    /// Its words, dragged on the part, back to where the app puts them.
    WordsBack {
        plane: u64,
        number: u64,
    },
    /// How many places a TYP with no number covers.
    Places {
        plane: u64,
        number: u64,
        count: u32,
    },
    /// Pick the faces or edges a row is measured between (`need` of them).
    Measure {
        plane: u64,
        number: u64,
        need: usize,
    },
    /// The face picked so far is all there is: a round one's own size.
    MeasureNow,
    MeasureCancel,
    /// A text of the title block or a table is a dimension: said so, and the print read again.
    CountIn {
        plane: u64,
        index: usize,
        text: String,
        units: &'static str,
    },
    /// "Point at face" given up (its button pressed again).
    PointCancel,
    ZeroMove {
        plane: u64,
    },
    /// "Read in mm" or "Read in inches": the print again, in that unit.
    ReadIn {
        plane: u64,
        units: &'static str,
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

/// What the card shows of a print just read: its pictures are cut afresh, and "a newer print may
/// be there" goes once that print couldn't be read or another one was.
fn take_up_read(card: &mut Card) {
    let Some((path, plane)) = JUST_READ.with(|r| r.borrow_mut().take()) else { return };
    card.unsure.take_if(|(of, _)| plane.is_none() || *of != path);
    if let Some(plane) = plane {
        card.pages.retain(|(p, _), _| *p != plane);
        card.pictures.retain(|(p, _), _| *p != plane);
    }
}

fn tick(app: &mut SolveApp, ctx: &egui::Context, card: &mut Card) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        finish_read(app, ctx);
        // One looked for to be shown is `show`'s.
        if SHOW_FOUND.with(std::cell::Cell::get).is_none()
            && let Some(answer) = finish_find(app, ctx)
        {
            found(app, card, answer);
        }
    }
    take_up_read(card);
    refresh(app, card);
    // "Point at face" waiting for a face: the first face clicked on the model takes the note.
    // Esc gives up "Point at face" (Vera): a face picked after it does nothing.
    if card.pointing.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        card.pointing = None;
        app.set_localized_status(tr!("ui.print_rows.point_cancelled").to_string(), false);
    }
    if card.measuring.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        card.measuring = None;
        app.set_localized_status(tr!("ui.print_rows.measure_cancelled").to_string(), false);
    }
    take_picked(app, card);
    if let Some((plane, number)) = card.pointing
        && let Some(face) = selected_face(app)
    {
        card.pointing = None;
        point_at(app, card, plane, number, face);
    }
    if let Some(pdf) = SPANS_FOR.with(|c| c.borrow_mut().take()) {
        run_ask(app, card, Ask::SpansFor(pdf));
    }
    if let Some((plane, pdf)) = TAGGED_FOR.with(|c| c.borrow_mut().take()) {
        run_ask(app, card, Ask::TaggedSave { plane, pdf });
    }
    if !std::mem::take(&mut card.drawn) {
        card.hovered.clear();
        card.selected.clear();
        // Folded away, nothing says that a face is waited for.
        card.measuring = None;
        card.row = None;
    }
    // The callouts on the part, linked both ways with the rows, then the print beside the list.
    let mut linked = crate::manufacture_print_dims::hovered().map(|(row, _)| row);
    if let Some((row, sub)) = crate::manufacture_print_dims::clicked() {
        card.print = Some(row.0);
        card.scroll_to = Some(row);
        // One place's tag lights that place; the callout itself, all of them.
        card.place = sub.map(|sub| (row, u64::from(sub)));
        crate::panel_runtime::bring_to_front(app, "print-callouts");
        ctx.request_repaint();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let prints = card.reply.as_ref().ok().and_then(|r| r["prints"].as_array().cloned()).unwrap_or_default();
        let from_print = crate::manufacture_print_view::show(app, ctx, &prints, card.row, card.open);
        if from_print.sized.is_some() {
            app.preferences.cam_print_window = from_print.sized;
        }
        if let Some((plane, _)) = from_print.clicked {
            card.print = Some(plane);
            card.scroll_to = from_print.clicked;
            // Its row is in the list, which may be behind another tab.
            crate::panel_runtime::bring_to_front(app, "print-callouts");
        }
        linked = from_print.hovered.or(from_print.clicked).or(linked);
    }
    if linked != card.linked {
        ctx.request_repaint();
    }
    card.linked = linked;
    if !card.hovered.is_empty() {
        ctx.request_repaint();
    }
}

fn run_ask(app: &mut SolveApp, card: &mut Card, ask: Ask) {
    let reply = match ask {
        Ask::Stop => {
            // Only a print still being read is dropped; a tagged copy's stays as it is.
            if reading() {
                card.unsure = None;
            }
            return stop_work(app);
        }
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
        Ask::CountIn { plane, index, text, units } => {
            if reading() {
                return;
            }
            match app.run(COUNT_IN, json!({"plane": plane, "index": index, "text": text})) {
                Ok(_) => run_ask(app, card, Ask::ReadIn { plane, units }),
                Err(e) => app.set_status(e, true),
            }
            return;
        }
        Ask::ReadIn { plane, units } => {
            let document = app.session.document_id.clone();
            match PDFS.with(|c| c.borrow().get(&(document, plane)).cloned()) {
                Some(pdf) => read_in(app, pdf, units),
                None => app.pick_file(tr!("ui.print_rows.read"), &["pdf"], move |app, path| {
                    if let Some(path) = path {
                        read_in(app, path, units);
                    }
                }),
            }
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
            view_print(app, plane);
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
        Ask::Measure { plane, number, need } => {
            card.pointing = None;
            // Faces already picked are the ones when there are just enough; else the next clicked.
            let picked = selected_ends(app, need);
            app.session.selection.clear();
            let ready = picked.len() == need;
            card.measuring = Some(Measuring { key: (plane, number), need, picked: if ready { picked } else { Vec::new() } });
            if ready {
                measure_now(app, card);
            }
            return;
        }
        Ask::MeasureNow => return measure_now(app, card),
        Ask::MeasureCancel => {
            card.measuring = None;
            app.set_localized_status(tr!("ui.print_rows.measure_cancelled").to_string(), false);
            return;
        }
        Ask::PointAt { plane, number } => {
            card.measuring = None;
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
        Ask::WordsBack { plane, number } => app.run(MOVE_WORDS, json!({"plane": plane, "rows": [number]})),
        Ask::LeaveOff { plane, number } => app.run(LEAVE_OFF, json!({"plane": plane, "rows": [number]})),
        Ask::Places { plane, number, count } => app.run(PLACES_SAID, json!({"plane": plane, "row": number, "count": count})),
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
                .enumerate()
                .filter_map(|(k, (axis, mm))| {
                    let mm = mm.as_f64().filter(|mm| mm.abs() > 0.0)?;
                    let len = |mm: f64| format_length(mm, &unit, PLACES);
                    Some(list::zero_on(&format!("{axis} {}", len(mm)), &v["round_mm"][k], &len))
                })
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
            if let Some((left, others)) = v["left"].as_array().and_then(|l| l.split_first()) {
                let mut text = tr!("ui.print_rows.not_done", number = &left["number"].to_string(), why = left["why"].as_str().unwrap_or_default());
                if !others.is_empty() {
                    let numbers: Vec<String> = others.iter().map(|r| format!("F{}", r["number"])).collect();
                    text = format!("{text} {}", tr!("ui.print_rows.also_left", numbers = &numbers.join(", ")));
                }
                app.set_status(text, true);
            } else if let Some(kept) = v["accepted"].as_array().into_iter().flatten().find(|r| r["kept_as_note"].is_string()) {
                let text =
                    tr!("ui.print_rows.kept_as_note", number = &kept["number"].to_string(), why = kept["kept_as_note"].as_str().unwrap_or_default());
                app.set_status(text, true);
            } else {
                let unsure = v["accepted"].as_array().into_iter().flatten().filter(|r| r["one_of"].is_u64());
                let numbers: Vec<String> = unsure.map(|r| r["number"].to_string()).collect();
                if !numbers.is_empty() {
                    app.set_status(tr!("ui.print_rows.one_of_said", numbers = &numbers.join(", ")), true);
                }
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
    let progress = start_work(PrintStep::Tagging);
    let started = std::thread::Builder::new().name("print-tagged".into()).spawn(move || {
        let made = progress.run(|| job.write()).map(|made| (made.file, made.drawn as u64, made.skipped.len()));
        let _ = tx.send(made.map_err(|e| e.to_string()));
    });
    match started {
        Ok(_) => TAGGING.with(|t| *t.borrow_mut() = Some(rx)),
        Err(e) => {
            end_work();
            app.set_status(e.to_string(), true);
        }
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
    let stopped = end_work_stopped(app);
    match answer {
        Ok(Err(_)) if stopped => {}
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
    selected_faces(app).into_iter().next()
}

fn selected_faces(app: &SolveApp) -> Vec<(String, usize)> {
    let face = |s: &Sel| match s {
        Sel::Face { body, index, .. } => Some((body.clone(), *index)),
        _ => None,
    };
    app.session.selection.iter().filter_map(face).collect()
}

/// The faces selected, and the edges when the row is measured between two things.
fn selected_ends(app: &SolveApp, need: usize) -> Vec<Picked> {
    let end = |s: &Sel| match s {
        Sel::Face { body, index, .. } => Some(Picked::Face(body.clone(), *index)),
        Sel::Edge { body, index, .. } if need == 2 => Some(Picked::Edge(body.clone(), *index)),
        _ => None,
    };
    app.session.selection.iter().filter_map(end).collect()
}

/// Takes the faces and edges clicked while a row is being measured, one after the other (a plain
/// click would let go of the one before), and measures once there are enough.
fn take_picked(app: &mut SolveApp, card: &mut Card) {
    let Some(measuring) = card.measuring.as_mut() else { return };
    let picked = selected_ends(app, measuring.need);
    if picked.is_empty() {
        return;
    }
    app.session.selection.clear();
    for end in picked {
        if measuring.picked.len() < measuring.need && !measuring.picked.contains(&end) {
            measuring.picked.push(end);
        }
    }
    if measuring.picked.len() == measuring.need {
        measure_now(app, card);
    }
}

/// Measures the row between the faces picked and says what came of it. Faces that can't be
/// measured are let go of with the reason, and the next ones clicked are tried.
fn measure_now(app: &mut SolveApp, card: &mut Card) {
    let Some(mut measuring) = card.measuring.take() else { return };
    let (plane, number) = measuring.key;
    let (mut faces, mut edges) = (Vec::new(), Vec::new());
    for end in &measuring.picked {
        match end {
            Picked::Face(body, index) => faces.push(json!({"body": body, "index": index})),
            Picked::Edge(body, index) => edges.push(json!({"body": body, "index": index})),
        }
    }
    match app.run(MEASURE_FACES, json!({"plane": plane, "row": number, "faces": faces, "edges": edges})) {
        Ok(v) => {
            let unit = crate::length_input::unit(&app.session.doc).to_string();
            let size = v["model_mm"].as_f64().unwrap_or_default();
            let size = if v["what"] == "angle" { format!("{size:.2}\u{00B0}") } else { format_length(size, &unit, PLACES) };
            let number = number.to_string();
            // The row says it in red; it is a result, not something that went wrong.
            let text = if v["status"] == "outside" {
                tr!("ui.print_rows.measured_outside", number = &number, size = &size)
            } else {
                tr!("ui.print_rows.measured", number = &number, size = &size)
            };
            let (how, also) = list::ways(&v, &|mm| format_length(mm, &unit, PLACES));
            let text: Vec<String> = [Some(text.to_string()), how, also].into_iter().flatten().collect();
            app.set_localized_status(text.join(" "), false);
        }
        Err(e) => {
            measuring.picked.clear();
            card.measuring = Some(measuring);
            app.set_localized_status(crate::i18n::tr_engine_error(&e).to_string(), true);
        }
    }
    card.read = u64::MAX;
    refresh(app, card);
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
fn read_print(app: &mut SolveApp, path: &str, spans: Option<&str>) -> Option<u64> {
    let mut params = json!({ "path": path });
    if let Some(spans) = spans {
        params["scan_spans"] = json!(spans);
    }
    if let Some((_, units)) = READ_IN.with(|r| r.borrow_mut().take()).filter(|(of, _)| of == path) {
        params["units"] = json!(units);
    }
    let read = app.run(READ, params);
    let plane = read.as_ref().ok().and_then(|v| v["plane"].as_u64());
    JUST_READ.with(|r| *r.borrow_mut() = Some((path.to_owned(), plane)));
    match read {
        Err(e) => app.set_status(e, true),
        Ok(v) => {
            if let Some(plane) = plane {
                let document = app.session.document_id.clone();
                PDFS.with(|c| c.borrow_mut().insert((document, plane), path.to_owned()));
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
    plane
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
pub(crate) mod tests;
