//! `solidcraft-cli print-callouts`: the callouts read from a customer's print PDF, numbered, with
//! where each sits on the sheet (cam-plan piece E2). Read-only: the PDF is never written.

use serde_json::{Value, json};
use solidcraft_engine::io::print_callouts::print_callouts;
use solidcraft_engine::io::print_read::read_print_text;

/// The largest print read.
const MAX_PRINT_BYTES: u64 = 256 << 20;
const SPANS: &str = "--spans";

fn usage() -> String {
    crate::command_usage("print-callouts", &[])
}

pub fn run(args: &[String]) -> Result<(), String> {
    crate::known_args("print-callouts", args, &["--json-out", "--model", "--units"], &[SPANS], true)?;
    let json_out = crate::json_out(args)?;
    let path = crate::positional(args).ok_or_else(usage)?;
    let size = std::fs::metadata(path).map_err(|e| format!("print-callouts: {path}: {e}"))?.len();
    if size > MAX_PRINT_BYTES {
        return Err(format!("print-callouts: {path} is larger than {} MB", MAX_PRINT_BYTES >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("print-callouts: {path}: {e}"))?;
    let text = read_print_text(&bytes).map_err(|e| format!("print-callouts: {path}: {e}"))?;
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
    }
    crate::print_json(&report, json_out)
}
