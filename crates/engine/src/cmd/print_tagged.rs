//! A tagged copy of a print (George, 2026-12-21: "show the pdf with the tags and a linked list"):
//! `print.tagged_copy` writes a new PDF of the print the list was read from with a numbered tag
//! beside each callout, the number being the row's F number, coloured by where the row stands.
//! The print itself is never written; the copy never replaces a file and never goes in an
//! `Approved_Prints` folder.

use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use solidcraft_doc::manufacture_print::PrintRow;

use super::CommandSpec;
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
    use solidcraft_io::print_tags::{Tag, tag_print};
    let record = s
        .doc
        .manufacture
        .prints
        .iter()
        .find(|r| r.plane == request.plane)
        .ok_or_else(|| bad(CMD, format!("no print is on plane {}", request.plane)))?;
    if in_approved_folder(&request.out) {
        return Err(bad(CMD, "a tagged copy never goes in the Approved_Prints folder: pick another folder"));
    }
    let (bytes, _) = super::print_read::read_files(&request.pdf, None).map_err(|e| bad(CMD, e))?;
    if let Some(sha) = record.sha256.as_deref()
        && super::print_read::sha256(&bytes) != sha
    {
        return Err(bad(CMD, "that PDF is not the print the list was read from: pick the print it was read from"));
    }
    let tags: Vec<Tag> =
        record.rows.iter().filter_map(|row| Some(Tag { number: row.number, page: row.page?, area: row.area?, status: status(s, row) })).collect();
    let mut skipped: Vec<String> = record
        .rows
        .iter()
        .filter(|row| row.page.is_none() || row.area.is_none())
        .map(|row| format!("F{}: its place on the print is not known", row.number))
        .collect();
    let tagged = tag_print(&bytes, &tags).map_err(|e| bad(CMD, e.to_string()))?;
    skipped.extend(tagged.skipped);
    solidcraft_io::safe_write::create_atomic(std::path::Path::new(&request.out), &tagged.pdf)
        .map_err(|e| bad(CMD, format!("{}: {e}", request.out)))?;
    Ok(PrintTaggedCopy { file: request.out.clone(), drawn: tagged.drawn, skipped })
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
    } else if noted && found {
        TagStatus::Waiting
    } else {
        TagStatus::NotFound
    }
}

/// Whether a path names a folder called `Approved_Prints` (any case) anywhere along it.
#[cfg(not(target_arch = "wasm32"))]
fn in_approved_folder(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part.eq_ignore_ascii_case(APPROVED_FOLDER))
}

#[cfg(test)]
mod tests {
    use super::in_approved_folder;

    #[test]
    fn a_copy_is_never_put_with_the_approved_prints() {
        assert!(in_approved_folder("K:/Jobs/ACME/123/Approved_Prints/123_Rev_A_Tagged.pdf"));
        assert!(in_approved_folder(r"K:\Jobs\ACME\123\APPROVED_PRINTS\x.pdf"));
        assert!(!in_approved_folder(r"K:\Jobs\ACME\123\Part Information\123_Rev_A_Tagged.pdf"));
        assert!(!in_approved_folder("/tmp/Approved_Prints_old.pdf"));
    }
}
