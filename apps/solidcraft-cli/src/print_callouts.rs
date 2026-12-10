//! `solidcraft-cli print-callouts`: the callouts read from a customer's print PDF, numbered, with
//! where each sits on the sheet (cam-plan piece E2). Read-only: the PDF is never written.

use serde_json::{Value, json};
use solidcraft_engine::io::print_callouts::print_callouts;
use solidcraft_engine::io::print_read::{page_pictures, read_print_text};

/// The largest print read.
const MAX_PRINT_BYTES: u64 = 256 << 20;
const SPANS: &str = "--spans";

fn usage() -> String {
    crate::command_usage("print-callouts", &[])
}

pub fn run(args: &[String]) -> Result<(), String> {
    crate::known_args(
        "print-callouts",
        args,
        &["--json-out", "--model", "--units", "--features-out", "--part", "--rev", "--name", "--picture-out", "--page"],
        &[SPANS],
        true,
    )?;
    if crate::flag(args, "--features-out").is_some() && crate::flag(args, "--model").is_none() {
        return Err("print-callouts: --features-out needs --model (the list says what the model measures)".to_owned());
    }
    let json_out = crate::json_out(args)?;
    let path = crate::positional(args).ok_or_else(usage)?;
    let size = std::fs::metadata(path).map_err(|e| format!("print-callouts: {path}: {e}"))?.len();
    if size > MAX_PRINT_BYTES {
        return Err(format!("print-callouts: {path} is larger than {} MB", MAX_PRINT_BYTES >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("print-callouts: {path}: {e}"))?;
    let text = read_print_text(&bytes).map_err(|e| format!("print-callouts: {path}: {e}"))?;
    if let Some(out) = crate::flag(args, "--picture-out") {
        let page = match crate::flag(args, "--page") {
            Some(n) => n.parse::<u32>().map_err(|_| format!("print-callouts: --page {n} is not a page number"))?,
            None => text.pages.iter().find(|p| p.spans.is_empty() && p.images > 0).map_or(1, |p| p.number),
        };
        let report = save_picture(&bytes, page, path, out)?;
        return crate::print_json(&report, json_out);
    }
    let with_spans = args.iter().any(|a| a == SPANS);
    let pages: Vec<Value> = text
        .pages
        .iter()
        .map(|p| {
            let mut page = json!({
                "number": p.number,
                "width_mm": p.width_mm,
                "height_mm": p.height_mm,
                "rotate": p.rotate,
                "span_count": p.spans.len(),
                "images": p.images,
                "skipped": p.skipped,
                "scan": p.spans.is_empty() && p.images > 0,
            });
            if with_spans {
                page["spans"] = json!(p.spans);
            }
            page
        })
        .collect();
    let callouts = print_callouts(&text.pages);
    let mut report = json!({
        "print": path,
        "pages": pages,
        "pages_not_read": text.pages_not_read,
        "skipped": text.skipped,
        "callouts": callouts,
    });
    // With the part's model: each callout matched to the model's exact sizes (`print.match`).
    if let Some(model) = crate::flag(args, "--model") {
        let mut s = crate::load(model)?;
        let mut p = json!({"callouts": report["callouts"].clone()});
        if let Some(units) = crate::flag(args, "--units") {
            p["units"] = json!(units);
        }
        report["model"] = json!(model);
        report["match"] = s.execute("print.match", &p).map_err(|e| format!("print-callouts: print.match: {e}"))?;
        if let Some(out) = crate::flag(args, "--features-out") {
            report["features"] = save_features(&mut s, args, path, &bytes, &report, out)?;
        }
    }
    crate::print_json(&report, json_out)
}

/// A page's pictures written beside `out` with the extension of their kind (`.jpg` as stored,
/// else `.png`), `-2`, `-3`... added after the first when there are several, never over a file;
/// the report says where each one's pixels sit on the sheet.
fn save_picture(bytes: &[u8], page: u32, print: &str, out: &str) -> Result<Value, String> {
    let pictures = page_pictures(bytes, page).map_err(|e| format!("print-callouts: {print}: {e}"))?;
    let base = std::path::Path::new(out);
    let stem = base.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "picture".to_owned());
    let mut written = Vec::new();
    for picture in &pictures {
        let name = if picture.picture == 1 { stem.clone() } else { format!("{stem}-{}", picture.picture) };
        let file = base.with_file_name(name).with_extension(picture.format);
        let mut f =
            std::fs::OpenOptions::new().write(true).create_new(true).open(&file).map_err(|e| format!("print-callouts: {}: {e}", file.display()))?;
        std::io::Write::write_all(&mut f, &picture.bytes).map_err(|e| format!("print-callouts: {}: {e}", file.display()))?;
        let mut row = json!(picture);
        row["file"] = json!(file.display().to_string());
        written.push(row);
    }
    let warnings: Vec<String> = pictures
        .iter()
        .filter(|p| p.short_rows > 0)
        .map(|p| format!("picture {} stops {} rows short of its {}: its bottom is missing, not blank", p.picture, p.short_rows, p.height_px))
        .collect();
    Ok(json!({"print": print, "page": page, "pictures": written, "warnings": warnings}))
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

/// Make the numbered feature list (`print.features`) and save it, never over an existing file.
fn save_features(s: &mut solidcraft_engine::Session, args: &[String], path: &str, bytes: &[u8], report: &Value, out: &str) -> Result<Value, String> {
    use sha2::{Digest, Sha256};
    let file = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned());
    let (number, revision) = part_from_file(&file);
    let number = crate::flag(args, "--part").map_or(number, str::to_owned);
    let revision = crate::flag(args, "--rev").map(str::to_owned).or(revision);
    let sha: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    let mut p = json!({
        "callouts": report["callouts"].clone(),
        "pages": report["pages"].as_array().into_iter().flatten().map(|pg| json!({
            "number": pg["number"], "width_mm": pg["width_mm"], "height_mm": pg["height_mm"], "scan": pg["scan"],
        })).collect::<Vec<_>>(),
        "part": {"number": number, "revision": revision, "name": crate::flag(args, "--name")},
        "print": {"file": file, "sha256": sha},
    });
    if let Some(units) = crate::flag(args, "--units") {
        p["units"] = json!(units);
    }
    let made = s.execute("print.features", &p).map_err(|e| format!("print-callouts: print.features: {e}"))?;
    let text = serde_json::to_string_pretty(&made["list"]).map_err(|e| format!("print-callouts: {e}"))?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|e| format!("print-callouts: {out}: {e} (the feature list is never written over an existing file)"))?;
    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| format!("print-callouts: {out}: {e}"))?;
    Ok(json!({
        "saved": out,
        "suggested_name": made["file_name"],
        "rows": made["rows"],
        "needs_review": made["needs_review"],
        "unmatched": made["unmatched"],
    }))
}

#[cfg(test)]
mod tests {
    use super::part_from_file;

    #[test]
    fn a_prints_name_gives_its_part_and_revision() {
        assert_eq!(part_from_file("2-15634_Rev_C.pdf"), ("2-15634".to_owned(), Some("C".to_owned())));
        assert_eq!(part_from_file("104082-4772-0033_REV_02.PDF"), ("104082-4772-0033".to_owned(), Some("02".to_owned())));
        assert_eq!(part_from_file("plate.pdf"), ("plate".to_owned(), None));
        assert_eq!(part_from_file("_Rev_A.pdf"), ("_Rev_A".to_owned(), None));
    }
}
