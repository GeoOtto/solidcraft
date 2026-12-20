//! `print.read`: the customer's print PDF read in the app and put on the model in one press, as
//! `solidcraft-cli print-callouts` + `print.to_model` do: the callouts off the PDF's text, matched to
//! the model, each row a "(from print, not OK'd)" note waiting for a person on the Print Callouts
//! card (cam-plan "Print callouts onto the model"). The PDF is only read, never written or kept:
//! the design keeps its file name and SHA-256. A scanned page has no text to read here; it is named
//! in the reply and read through the CLI's scan route.

use serde_json::{Value, json};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::print_features::{PrintRead, PrintReadParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.read";
const CONTRACT: TypedContract<PrintReadParams> = TypedContract::new();

/// The largest print read, bytes (as the CLI).
const MAX_PRINT_BYTES: u64 = 256 << 20;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Read Print", crate::checked!("print.read", print_read))
    .begins_edit()
    .icon("import")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintRead>)
    .params(
        "path: the print PDF, part?, revision? (default from the file name `<part>_Rev_<rev>.pdf`), name?, units? (in|mm), bodies? → \
         file, part, revision, callouts_read, scan_pages, plane, plane_name, notes, left_off, changed_print. Reads the PDF's text (never \
         writes it), finds the callouts and puts them on the model as print.to_model does: each a note marked not OK'd until accepted. \
         A scanned page has no text and is only named. One undo step.",
    )];

fn print_read(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintReadParams = crate::schema::read(CMD, p)?;
    read_and_place(s, request)
}

#[cfg(target_arch = "wasm32")]
fn read_and_place(_s: &mut Session, _request: PrintReadParams) -> Result<Value> {
    Err(bad(CMD, "a print is read in the desktop app"))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_and_place(s: &mut Session, request: PrintReadParams) -> Result<Value> {
    use sha2::{Digest, Sha256};
    use solidcraft_io::print_callouts::print_callouts;
    use solidcraft_io::print_read::read_print_text;

    use std::io::Read;

    let path = std::path::Path::new(&request.path);
    // Read at most one byte past the cap, so a file that grows while it is read is still refused.
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PRINT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| bad(CMD, format!("{}: {e}", request.path)))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PRINT_BYTES {
        return Err(bad(CMD, format!("the print is larger than {} MB", MAX_PRINT_BYTES >> 20)));
    }
    let text = read_print_text(&bytes).map_err(|e| bad(CMD, format!("the print could not be read: {e}")))?;
    let scan_pages: Vec<u32> = text.pages.iter().filter(|p| p.spans.is_empty() && p.images > 0).map(|p| p.number).collect();
    let callouts = print_callouts(&text.pages);
    let callouts_read = callouts.len();
    if callouts.is_empty() {
        return Err(bad(
            CMD,
            if !scan_pages.is_empty() {
                "the print is a scanned picture with no text in it, so it can't be read here yet".to_owned()
            } else if text.pages.iter().all(|p| p.spans.is_empty()) {
                "the print has no text layer (its words are drawn as lines), so it can't be read here".to_owned()
            } else {
                "no callouts were found on the print".to_owned()
            },
        ));
    }
    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| request.path.clone());
    let (number, revision) = part_from_file(&file);
    let number = request.part.unwrap_or(number);
    let revision = request.revision.or(revision);
    let sha: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let pages: Vec<Value> = text
        .pages
        .iter()
        .map(|p| json!({"number": p.number, "width_mm": p.width_mm, "height_mm": p.height_mm, "scan": p.spans.is_empty() && p.images > 0}))
        .collect();
    let mut params = json!({
        "callouts": callouts,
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
    let placed = s.execute("print.to_model", &params)?;
    let reply = PrintRead {
        file,
        part: number,
        revision,
        callouts_read,
        scan_pages,
        plane: placed["plane"].as_u64().unwrap_or_default(),
        plane_name: placed["plane_name"].as_str().unwrap_or_default().to_owned(),
        notes: placed["notes"].as_array().map_or(0, Vec::len),
        left_off: placed["left_off"].as_array().map_or(0, Vec::len),
        changed_print: placed["changed_print"] == true,
    };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// The part number and revision a print's file name gives: `<part>_Rev_<rev>.pdf` (the shop's
/// Approved_Prints names), else the whole name as the part with no revision.
fn part_from_file(file: &str) -> (String, Option<String>) {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let lower = stem.to_ascii_lowercase();
    match lower.rfind("_rev_") {
        Some(i) if i > 0 && i + 5 < stem.len() => (stem[..i].to_owned(), Some(stem[i + 5..].to_owned())),
        _ => (stem.to_owned(), None),
    }
}
