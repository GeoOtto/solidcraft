//! A tagged copy of a print (George, 2026-12-21: "show the pdf with the tags and a linked list"):
//! `print.tagged_copy` writes a new PDF of the print the list was read from with a numbered tag
//! beside each callout, the number being the row's F number, coloured by where the row stands.
//! The print itself is never written; the copy never replaces a file and never goes in an
//! `Approved_Prints` folder.

use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use solidcraft_doc::manufacture_print::PrintRow;

use super::CommandSpec;
#[cfg(not(target_arch = "wasm32"))]
use super::print_progress::{self, PRINT_STOPPED, PrintStep};
use crate::params::bad;
use crate::schema::print_features::{PrintTaggedCopy, PrintTaggedCopyParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.tagged_copy";
const CONTRACT: TypedContract<PrintTaggedCopyParams> = TypedContract::new();
/// The folder a customer's approved prints are kept in: a tagged copy never goes there.
#[cfg(not(target_arch = "wasm32"))]
const APPROVED_FOLDER: &str = "approved_prints";

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Tagged Print Copy", crate::checked!("print.tagged_copy", tagged_copy))
    .icon("export")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintTaggedCopy>)
    .noundo()
    .read_only()
    .params(
        "plane (the print's), pdf (the print it was read from: the same bytes), out (a new file) → file, drawn, skipped: [why]. \
         Writes a copy of the print with a numbered tag beside each callout (the row's F number): green OK'd, orange waiting, red \
         not found on the model, grey left off. Never writes the print, never replaces a file, never writes in an Approved_Prints \
         folder.",
    )];

fn tagged_copy(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintTaggedCopyParams = crate::schema::read(CMD, p)?;
    let made = write_copy(s, &request)?;
    serde_json::to_value(made).map_err(|e| EngineError::Other(e.to_string()))
}

#[cfg(target_arch = "wasm32")]
fn write_copy(_s: &mut Session, _request: &PrintTaggedCopyParams) -> Result<PrintTaggedCopy> {
    Err(bad(CMD, "a tagged print is written in the desktop app"))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_copy(s: &mut Session, request: &PrintTaggedCopyParams) -> Result<PrintTaggedCopy> {
    tagged_job(s, request.plane, &request.pdf, &request.out)?.write()
}

/// A tagged copy ready to write: all it needs from the design is taken, so the app writes it on
/// a worker thread (a print on a share can be slow) while the window keeps drawing.
#[cfg(not(target_arch = "wasm32"))]
pub struct TaggedJob {
    pdf: String,
    out: String,
    sha256: Option<String>,
    tags: Vec<solidcraft_io::print_tags::Tag>,
    skipped: Vec<String>,
}

/// What `print.tagged_copy` writes for the print on `plane`, taken from the design now.
#[cfg(not(target_arch = "wasm32"))]
pub fn tagged_job(s: &Session, plane: u64, pdf: &str, out: &str) -> Result<TaggedJob> {
    use solidcraft_io::print_tags::Tag;
    let record = s.doc.manufacture.prints.iter().find(|r| r.plane == plane).ok_or_else(|| bad(CMD, format!("no print is on plane {plane}")))?;
    if in_approved_folder(out) {
        return Err(bad(CMD, "a tagged copy never goes in the Approved_Prints folder: pick another folder"));
    }
    let tags: Vec<Tag> =
        record.rows.iter().filter_map(|row| Some(Tag { number: row.number, page: row.page?, area: row.area?, status: status(s, row) })).collect();
    let skipped = record
        .rows
        .iter()
        .filter(|row| row.page.is_none() || row.area.is_none())
        .map(|row| format!("F{}: its place on the print is not known", row.number))
        .collect();
    Ok(TaggedJob { pdf: pdf.to_owned(), out: out.to_owned(), sha256: record.sha256.clone(), tags, skipped })
}

#[cfg(not(target_arch = "wasm32"))]
impl TaggedJob {
    /// Reads the print, checks it is the one the list was read from, and writes the new file.
    pub fn write(self) -> Result<PrintTaggedCopy> {
        print_progress::step(PrintStep::Tagging);
        let (bytes, _) = super::print_read::read_files(&self.pdf, None).map_err(|e| bad(CMD, e))?;
        if let Some(sha) = self.sha256.as_deref()
            && super::print_read::sha256(&bytes) != sha
        {
            return Err(bad(CMD, "that PDF is not the print the list was read from: pick the print it was read from"));
        }
        let tagged = solidcraft_io::print_tags::tag_print(&bytes, &self.tags).map_err(|e| bad(CMD, e.to_string()))?;
        let mut skipped = self.skipped;
        skipped.extend(tagged.skipped);
        // Stop pressed: no file is made.
        if print_progress::stopped() {
            return Err(bad(CMD, PRINT_STOPPED));
        }
        solidcraft_io::safe_write::create_atomic(std::path::Path::new(&self.out), &tagged.pdf).map_err(|e| bad(CMD, format!("{}: {e}", self.out)))?;
        Ok(PrintTaggedCopy { file: self.out, drawn: tagged.drawn, skipped })
    }
}

/// A row's tag colour, from where it stands in `print.rows`.
#[cfg(not(target_arch = "wasm32"))]
fn status(s: &Session, row: &PrintRow) -> solidcraft_io::print_tags::TagStatus {
    use solidcraft_io::print_tags::TagStatus;
    let standing = super::print_accept::standing(s, row);
    let noted = row.note.is_some_and(|id| s.doc.notes.iter().any(|n| n.id == id));
    let found = row.size.as_ref().is_some_and(|z| z.status != "unmatched");
    if row.accepted && standing {
        TagStatus::Accepted
    } else if row.accepted {
        TagStatus::NotFound
    } else if row.left_off {
        TagStatus::LeftOut
    } else if noted && (found || row.never_looked_for()) {
        TagStatus::Waiting
    } else {
        TagStatus::NotFound
    }
}

/// Whether a path names a folder called `Approved_Prints` (any case) anywhere along it. Windows
/// drops a name's trailing dots and spaces, so `Approved_Prints.` is that folder too.
#[cfg(not(target_arch = "wasm32"))]
pub fn in_approved_folder(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(APPROVED_FOLDER))
}
