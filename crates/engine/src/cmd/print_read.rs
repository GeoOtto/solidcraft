//! `print.read`: the customer's print PDF read in the app and put on the model in one press, as
//! `solidcraft-cli print-callouts` + `print.to_model` do: the callouts off the PDF's text, matched to
//! the model, each row a "(not OK'd)" note waiting for a person on the Print Callouts
//! card (cam-plan "Print callouts onto the model"). The PDF is only read, never written or kept:
//! the design keeps its file name and SHA-256. A scanned page has no text to read here; it is named
//! in the reply and read through the CLI's scan route.

use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;
#[cfg(not(target_arch = "wasm32"))]
use solidcraft_doc::manufacture_print::PrintCrop;

use super::CommandSpec;
#[cfg(not(target_arch = "wasm32"))]
use super::print_progress::{self, PRINT_STOPPED, PrintStep};
#[cfg(not(target_arch = "wasm32"))]
use crate::EngineError;
use crate::params::bad;
use crate::schema::print_features::{PrintRead, PrintReadParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "print.read";
const CONTRACT: TypedContract<PrintReadParams> = TypedContract::new();

/// The largest print read, bytes (as the CLI).
#[cfg(not(target_arch = "wasm32"))]
const MAX_PRINT_BYTES: u64 = 256 << 20;
/// The largest spans file read, bytes.
#[cfg(not(target_arch = "wasm32"))]
const MAX_SPANS_BYTES: u64 = 16 << 20;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Read Print", crate::checked!("print.read", print_read))
    .begins_edit()
    .icon("import")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintRead>)
    .params(
        "path: the print PDF, part?, revision? (default from the file name `<part>_Rev_<rev>.pdf`), name?, units? (in|mm), bodies?, scan_spans? → \
         file, part, revision, callouts_read, scan_pages, plane, plane_name, notes, left_off, changed_print. Reads the PDF's text (never \
         writes it), finds the callouts and puts them on the model as print.to_model does: each a note marked not OK'd until accepted. \
         A scanned page has no text: with scan_spans (a spans file read off its picture, as the CLI's --scan-spans) its rows \
         come on marked as read from a scan, each with its crop of the picture (never in Accept all; accepted one at a time); \
         without, the page is only named in scan_pages. One undo step.",
    )];

fn print_read(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintReadParams = crate::schema::read(CMD, p)?;
    read_and_place(s, request)
}

#[cfg(target_arch = "wasm32")]
fn read_and_place(_s: &mut Session, _request: PrintReadParams) -> Result<Value> {
    Err(bad(CMD, "a print is read in the desktop app"))
}

/// A print read off disk and parsed, before anything goes on the model: the slow part of
/// `print.read`, which [`read_ahead`] does off the window thread.
#[cfg(not(target_arch = "wasm32"))]
struct Reading {
    /// The print's SHA-256 and its spans file's, which a cached reading must match.
    sha: String,
    spans_sha: Option<String>,
    /// Each page's number and size, mm, and whether it is a scan left unread.
    pages: Vec<(u32, f64, f64)>,
    scan_pages: Vec<u32>,
    scanned: Vec<Scanned>,
    callouts: Vec<solidcraft_io::print_callouts::Callout>,
}

/// The last print read ahead ([`read_ahead`]): `print.read` takes it when the files are the same.
#[cfg(not(target_arch = "wasm32"))]
static READ_AHEAD: std::sync::Mutex<Option<Ahead>> = std::sync::Mutex::new(None);

/// A reading made ahead on a worker: the print's path, its spans file's, both files' length and
/// modified time when the read began, and what was read.
#[cfg(not(target_arch = "wasm32"))]
type Ahead = (String, Option<String>, Stamps, std::sync::Arc<Reading>);
/// The print's and its spans file's length and modified time.
#[cfg(not(target_arch = "wasm32"))]
type Stamps = (Option<(u64, std::time::SystemTime)>, Option<Option<(u64, std::time::SystemTime)>>);

/// The length and modified time of the files a read takes, taken before they are read, so a file
/// changed while it is read never matches.
#[cfg(not(target_arch = "wasm32"))]
fn stamps(path: &str, scan_spans: Option<&str>) -> Stamps {
    let stamp = |p: &str| std::fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
    (stamp(path), scan_spans.map(stamp))
}

/// Reads and parses a print (and its spans file) without the session, so the app can do it on a
/// worker thread while the window keeps drawing; a `print.read` of the same files right after
/// takes this reading instead of parsing again. The files are read again then and must be the
/// same bytes. The error is the one `print.read` would give.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_ahead(path: &str, scan_spans: Option<&str>) -> std::result::Result<(), String> {
    keep_reading(path, scan_spans).map(|_| ())
}

#[cfg(not(target_arch = "wasm32"))]
fn keep_reading(path: &str, scan_spans: Option<&str>) -> std::result::Result<std::sync::Arc<Reading>, String> {
    // An older reading never outlives a read that fails (Vera on #585).
    if let Ok(mut last) = READ_AHEAD.lock() {
        *last = None;
    }
    print_progress::step(PrintStep::Opening);
    let stamped = stamps(path, scan_spans);
    let (bytes, spans) = read_files(path, scan_spans)?;
    let reading = std::sync::Arc::new(parse(&bytes, spans.as_ref())?);
    if let Ok(mut last) = READ_AHEAD.lock() {
        *last = Some((path.to_owned(), scan_spans.map(str::to_owned), stamped, std::sync::Arc::clone(&reading)));
    }
    Ok(reading)
}

/// [`read_ahead`], then what it says matched to the model on `copy`, a scratch copy of the
/// session: `print.read` of the same print in the same unit right after takes both, so only the
/// notes are put on while the window waits.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_ahead_for(mut copy: Session, path: &str, scan_spans: Option<&str>, units: Option<&str>) -> std::result::Result<(), String> {
    let reading = keep_reading(path, scan_spans)?;
    if print_progress::stopped() {
        return Err(PRINT_STOPPED.to_owned());
    }
    let mut request = json!({"path": path});
    if let Some(units) = units {
        request["units"] = json!(units);
    }
    let request: PrintReadParams = serde_json::from_value(request).map_err(|e| e.to_string())?;
    let (params, ..) = place_params(&reading, request);
    // A match that fails here fails the same way in `print.read`, which says why.
    let _ = super::print_features::match_ahead(&mut copy, &params);
    if print_progress::stopped() { Err(PRINT_STOPPED.to_owned()) } else { Ok(()) }
}

/// The print's bytes and, when given, its spans file's text with its name, both capped.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_files(path: &str, scan_spans: Option<&str>) -> std::result::Result<(Vec<u8>, Option<(String, String)>), String> {
    use std::io::Read;
    // Read at most one byte past the cap, so a file that grows while it is read is still refused.
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_PRINT_BYTES + 1).read_to_end(&mut bytes)).map_err(|e| format!("{path}: {e}"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PRINT_BYTES {
        return Err(format!("the print is larger than {} MB", MAX_PRINT_BYTES >> 20));
    }
    let spans = match scan_spans {
        Some(file) => {
            let mut raw = String::new();
            std::fs::File::open(file).and_then(|f| f.take(MAX_SPANS_BYTES + 1).read_to_string(&mut raw)).map_err(|e| format!("{file}: {e}"))?;
            if u64::try_from(raw.len()).unwrap_or(u64::MAX) > MAX_SPANS_BYTES {
                return Err(format!("{file}: larger than {} MB", MAX_SPANS_BYTES >> 20));
            }
            Some((file.to_owned(), raw))
        }
        None => None,
    };
    Ok((bytes, spans))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The print's text and callouts; spans read off a scan's pictures (by a person or an assistant,
/// as the CLI's --scan-spans) stand in for the text those pages lack, each page's pictures kept
/// for the crops.
#[cfg(not(target_arch = "wasm32"))]
fn parse(bytes: &[u8], spans_file: Option<&(String, String)>) -> std::result::Result<Reading, String> {
    use solidcraft_io::print_callouts::print_callouts;
    use solidcraft_io::print_read::{page_pictures, read_print_text_with};
    use solidcraft_io::print_scan::{parse_scan_spans, scan_page};

    // The pages are read on a thread of their own, so the progress goes along by hand.
    let progress = print_progress::current();
    let page = |page: usize, of: usize| {
        progress.as_ref().is_none_or(|p| {
            p.set(PrintStep::Page { page, of });
            !p.stopped()
        })
    };
    let read = read_print_text_with(bytes, &page);
    if print_progress::stopped() {
        return Err(PRINT_STOPPED.to_owned());
    }
    let mut text = read.map_err(|e| format!("the print could not be read: {e}"))?;
    let mut scanned: Vec<Scanned> = Vec::new();
    if let Some((file, raw)) = spans_file {
        let spans = parse_scan_spans(raw).map_err(|e| format!("{file}: {e}"))?;
        let mut numbers: Vec<u32> = spans.spans.iter().map(|sp| sp.page).collect();
        numbers.sort_unstable();
        numbers.dedup();
        for number in numbers {
            let Some(slot) = text.pages.iter_mut().find(|p| p.number == number) else {
                return Err(format!("{file}: the print has no page {number}"));
            };
            if !slot.spans.is_empty() {
                return Err(format!("{file}: page {number} has text of its own; spans are for a scanned page"));
            }
            let pictures = page_pictures(bytes, number).map_err(|e| format!("page {number}: {e}"))?;
            *slot = scan_page(number, &pictures, &spans.spans).map_err(|e| format!("{file}: {e}"))?;
            let named = spans
                .spans
                .iter()
                .filter(|sp| sp.page == number)
                .filter_map(|sp| {
                    let m = pictures.iter().find(|p| p.picture == sp.picture)?.to_sheet_mm;
                    let [[x0, y0], [x1, y1]] = sp.box_px;
                    let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                    Some((sp.picture, [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]))
                })
                .collect();
            scanned.push(Scanned { page: number, pictures, named });
        }
    }
    let scan_pages: Vec<u32> =
        text.pages.iter().filter(|p| p.spans.is_empty() && p.images > 0 && !scanned.iter().any(|sc| sc.page == p.number)).map(|p| p.number).collect();
    let mut callouts = print_callouts(&text.pages);
    for page in text.pages.iter().filter(|p| !p.spans.is_empty()) {
        if print_progress::stopped() {
            return Err(PRINT_STOPPED.to_owned());
        }
        // Lines that can't be read leave the words alone to tell what is a table's.
        let lines = solidcraft_io::print_lines::read_page_lines(bytes, page.number).ok();
        solidcraft_io::print_tables::mark_sheet_text(page, lines.as_ref(), &mut callouts);
    }
    for c in &mut callouts {
        c.scan = scanned.iter().any(|sc| sc.page == c.page);
    }
    if callouts.is_empty() {
        return Err(if !scan_pages.is_empty() {
            "the print is a scanned picture with no text in it: its numbers must first be read off the picture into a spans file (Read scanned print)"
                .to_owned()
        } else if text.pages.iter().all(|p| p.spans.is_empty()) {
            "the print has no text layer (its words are drawn as lines), so it can't be read here".to_owned()
        } else {
            "no callouts were found on the print".to_owned()
        });
    }
    Ok(Reading {
        sha: sha256(bytes),
        spans_sha: spans_file.map(|(_, raw)| sha256(raw.as_bytes())),
        pages: text.pages.iter().map(|p| (p.number, p.width_mm, p.height_mm)).collect(),
        scan_pages,
        scanned,
        callouts,
    })
}

/// What `print.to_model` is asked for a reading, and the print's file name, part and revision.
#[cfg(not(target_arch = "wasm32"))]
fn place_params(reading: &Reading, request: PrintReadParams) -> (Value, String, String, Option<String>) {
    let file = std::path::Path::new(&request.path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| request.path.clone());
    let (number, revision) = part_from_file(&file);
    let number = request.part.unwrap_or(number);
    let revision = request.revision.or(revision);
    let sha = reading.sha.clone();
    let pages: Vec<Value> = reading
        .pages
        .iter()
        .map(|(number, width, height)| json!({"number": number, "width_mm": width, "height_mm": height, "scan": reading.scan_pages.contains(number)}))
        .collect();
    let mut params = json!({
        "callouts": reading.callouts,
        "pages": pages,
        "part": {"number": number, "revision": revision, "name": request.name},
        "print": {"file": file, "sha256": sha},
    });
    if let Some(units) = request.units {
        params["units"] = json!(units);
    }
    if let Some(bodies) = request.bodies {
        params["bodies"] = json!(bodies);
    }
    (params, file, number, revision)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_and_place(s: &mut Session, request: PrintReadParams) -> Result<Value> {
    use solidcraft_io::print_crop::crop_rect;

    // The reading done ahead on a worker, when it is of these very files: the same length and
    // modified time take it without reading the files again here (a 50 MB scan would pause the
    // window); else the files are read, and their SHA-256 must match, or they are read now.
    let of_these = |ahead: &mut Ahead| ahead.0 == request.path && ahead.1 == request.scan_spans;
    let ahead = READ_AHEAD.lock().ok().and_then(|mut last| last.take_if(of_these));
    let reading = match ahead {
        Some((_, _, stamped, reading))
            if stamped.0.is_some()
                && stamped.1.is_none_or(|spans| spans.is_some())
                && stamped == stamps(&request.path, request.scan_spans.as_deref()) =>
        {
            reading
        }
        ahead => {
            let (bytes, spans) = read_files(&request.path, request.scan_spans.as_deref()).map_err(|e| bad(CMD, e))?;
            match ahead {
                Some((_, _, _, reading))
                    if reading.sha == sha256(&bytes) && reading.spans_sha == spans.as_ref().map(|(_, raw)| sha256(raw.as_bytes())) =>
                {
                    reading
                }
                _ => std::sync::Arc::new(parse(&bytes, spans.as_ref()).map_err(|e| bad(CMD, e))?),
            }
        }
    };
    let (params, file, number, revision) = place_params(&reading, request);
    let (scan_pages, scanned) = (&reading.scan_pages, &reading.scanned);
    let callouts_read = reading.callouts.len();
    let placed = s.execute("print.to_model", &params)?;

    // Each scan row's crop of the picture it was read off: which picture and which pixels, so
    // the person accepting it can see the print (the picture itself is not kept).
    let plane = placed["plane"].as_u64().unwrap_or_default();
    if !scanned.is_empty()
        && let Some(index) = s.doc.manufacture.prints.iter().position(|r| r.plane == plane)
    {
        let mut record = s.doc.manufacture.prints[index].clone();
        for row in record.rows.iter_mut().filter(|r| r.scan && !r.accepted && !r.left_off) {
            let found = match (row.page, row.area) {
                (Some(page), Some(area)) => match scanned.iter().find(|sc| sc.page == page) {
                    Some(sc) => crop_rect(&sc.pictures, area, &sc.named).map(|(k, rect)| (sc.pictures[k].picture, rect)),
                    None => Err(format!("page {page}'s pictures were not read")),
                },
                _ => Err("the row has no place on the print".to_owned()),
            };
            match found {
                Ok((picture, rect_px)) => {
                    row.crop = Some(PrintCrop { picture, rect_px });
                    row.no_crop = None;
                }
                Err(why) => {
                    row.crop = None;
                    row.no_crop = Some(why);
                }
            }
        }
        super::manufacture::manufacture(s).prints[index] = record;
    }
    let reply = PrintRead {
        file,
        part: number,
        revision,
        callouts_read,
        scan_pages: scan_pages.clone(),
        plane,
        plane_name: placed["plane_name"].as_str().unwrap_or_default().to_owned(),
        notes: placed["notes"].as_array().map_or(0, Vec::len),
        left_off: placed["left_off"].as_array().map_or(0, Vec::len),
        changed_print: placed["changed_print"] == true,
    };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// A page read from a scan's spans: its pictures, and each span's picture and middle on the sheet.
#[cfg(not(target_arch = "wasm32"))]
struct Scanned {
    page: u32,
    pictures: Vec<solidcraft_io::print_read::PagePicture>,
    named: Vec<(u32, [f64; 2])>,
}

/// The part number and revision a print's file name gives: `<part>_Rev_<rev>.pdf` (the shop's
/// Approved_Prints names), else the whole name as the part with no revision.
#[cfg(not(target_arch = "wasm32"))]
fn part_from_file(file: &str) -> (String, Option<String>) {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let lower = stem.to_ascii_lowercase();
    match lower.rfind("_rev_") {
        Some(i) if i > 0 && i + 5 < stem.len() => (stem[..i].to_owned(), Some(stem[i + 5..].to_owned())),
        _ => (stem.to_owned(), None),
    }
}
