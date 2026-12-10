//! `solidcraft-cli print-callouts`: the callouts read from a customer's print PDF, numbered, with
//! where each sits on the sheet (cam-plan piece E2). Read-only: the PDF is never written.

use serde_json::{Value, json};
use solidcraft_engine::io::print_callouts::print_callouts;
use solidcraft_engine::io::print_read::{PagePicture, PrintPage, page_pictures, read_print_text};
use solidcraft_engine::io::print_scan::{parse_scan_spans, scan_page};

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
        &["--json-out", "--model", "--units", "--features-out", "--part", "--rev", "--name", "--picture-out", "--page", "--scan-spans"],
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
    let mut text = read_print_text(&bytes).map_err(|e| format!("print-callouts: {path}: {e}"))?;
    // Spans read off a scan's pictures stand in for the text those pages lack.
    let mut scanned: Vec<Scanned> = Vec::new();
    if let Some(file) = crate::flag(args, "--scan-spans") {
        let raw = std::fs::read_to_string(file).map_err(|e| format!("print-callouts: {file}: {e}"))?;
        let spans = parse_scan_spans(&raw).map_err(|e| format!("print-callouts: {file}: {e}"))?;
        let mut numbers: Vec<u32> = spans.spans.iter().map(|s| s.page).collect();
        numbers.sort_unstable();
        numbers.dedup();
        for number in numbers {
            let Some(slot) = text.pages.iter_mut().find(|p| p.number == number) else {
                return Err(format!("print-callouts: {file}: the print has no page {number}"));
            };
            if !slot.spans.is_empty() {
                return Err(format!("print-callouts: {file}: page {number} has text of its own; spans are for a scan page"));
            }
            let pictures = page_pictures(&bytes, number).map_err(|e| format!("print-callouts: {path}: {e}"))?;
            let page: PrintPage = scan_page(number, &pictures, &spans.spans).map_err(|e| format!("print-callouts: {file}: {e}"))?;
            *slot = page;
            // Where each span sits on the sheet and the picture it names, for its row's crop.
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
                "read_from_scan": scanned.iter().any(|sc| sc.page == p.number),
            });
            if with_spans {
                page["spans"] = json!(p.spans);
            }
            page
        })
        .collect();
    let mut callouts = print_callouts(&text.pages);
    for c in callouts.iter_mut() {
        c.scan = scanned.iter().any(|sc| sc.page == c.page);
    }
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
            report["features"] = save_features(&mut s, args, path, &bytes, &report, out, &scanned)?;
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
fn save_features(
    s: &mut solidcraft_engine::Session,
    args: &[String],
    path: &str,
    bytes: &[u8],
    report: &Value,
    out: &str,
    scanned: &[Scanned],
) -> Result<Value, String> {
    use sha2::{Digest, Sha256};
    let file = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned());
    let (number, revision) = part_from_file(&file);
    let number = crate::flag(args, "--part").map_or(number, str::to_owned);
    let revision = crate::flag(args, "--rev").map(str::to_owned).or(revision);
    let sha: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    let mut p = json!({
        "callouts": report["callouts"].clone(),
        "pages": report["pages"].as_array().into_iter().flatten().map(|pg| json!({
            "number": pg["number"], "width_mm": pg["width_mm"], "height_mm": pg["height_mm"], "scan": pg["scan"] == true && pg["read_from_scan"] != true,
        })).collect::<Vec<_>>(),
        "part": {"number": number, "revision": revision, "name": crate::flag(args, "--name")},
        "print": {"file": file, "sha256": sha},
    });
    if let Some(units) = crate::flag(args, "--units") {
        p["units"] = json!(units);
    }
    let mut made = s.execute("print.features", &p).map_err(|e| format!("print-callouts: print.features: {e}"))?;
    if std::path::Path::new(out).exists() {
        return Err(format!("print-callouts: {out}: it exists (the feature list is never written over an existing file)"));
    }
    let crops = crop_scan_rows(&mut made["list"], scanned, out)?;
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
        "crops": crops,
    }))
}

/// Room round a scan row's box in its crop, millimetres on the sheet.
const CROP_MARGIN_MM: f64 = 3.0;

/// Each scan row's crop of the picture it was read off, written beside the list as
/// `scan-p<page>-F<row>.png` (named from numbers only) and named in the row's `picture`, so the
/// person accepting it compares the number with the print, not with the reading of it. A scan row
/// that gets no crop says why in the list's warnings: with no picture it cannot be accepted.
fn crop_scan_rows(list: &mut Value, scanned: &[Scanned], out: &str) -> Result<Vec<String>, String> {
    let folder = std::path::Path::new(out).parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    let mut written = Vec::new();
    let mut warnings = Vec::new();
    let mut decoded: Vec<((u32, u32), image::DynamicImage)> = Vec::new();
    for f in list["features"].as_array_mut().into_iter().flatten() {
        if f["source"] != "scan" {
            continue;
        }
        let number = f["number"].as_u64().unwrap_or(0);
        let place = f["print"]["page"]
            .as_u64()
            .zip(f["print"]["box"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).filter(|a| a.len() == 4));
        let found = match place {
            None => Err("the row has no place on the print".to_owned()),
            Some((page, area)) => match scanned.iter().find(|sc| u64::from(sc.page) == page) {
                None => Err(format!("page {page}'s pictures were not read")),
                Some(sc) => crop_rect(&sc.pictures, [area[0], area[1], area[2], area[3]], &sc.named).map(|(k, rect)| (page, &sc.pictures[k], rect)),
            },
        };
        let (page, pic, rect) = match found {
            Ok(found) => found,
            Err(why) => {
                warnings.push(format!("F{number}: no picture crop could be made: {why}"));
                continue;
            }
        };
        let key = (pic.page, pic.picture);
        if !decoded.iter().any(|(k, _)| *k == key) {
            let img = image::load_from_memory(&pic.bytes).map_err(|e| format!("print-callouts: page {page} picture {}: {e}", pic.picture))?;
            decoded.push((key, img));
        }
        let Some((_, img)) = decoded.iter().find(|(k, _)| *k == key) else { continue };
        let clamp = |v: f64, hi: u32| v.clamp(0.0, f64::from(hi)) as u32;
        let (x0, x1) = (clamp(rect[0].floor(), img.width()), clamp(rect[2].ceil(), img.width()));
        let (y0, y1) = (clamp(rect[1].floor(), img.height()), clamp(rect[3].ceil(), img.height()));
        if x1 <= x0 || y1 <= y0 {
            warnings.push(format!("F{number}: no picture crop could be made: its box falls outside picture {}", pic.picture));
            continue;
        }
        let name = format!("scan-p{page}-F{number}.png");
        let file = folder.join(&name);
        let crop = img.crop_imm(x0, y0, x1 - x0, y1 - y0);
        let mut png = std::io::Cursor::new(Vec::new());
        crop.write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("print-callouts: {}: {e}", file.display()))?;
        let mut fh = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
            .map_err(|e| format!("print-callouts: {}: {e} (a crop is never written over a file)", file.display()))?;
        std::io::Write::write_all(&mut fh, png.get_ref()).map_err(|e| format!("print-callouts: {}: {e}", file.display()))?;
        f["picture"] = json!(name);
        written.push(name);
    }
    if !warnings.is_empty() {
        if !list["warnings"].is_array() {
            list["warnings"] = json!([]);
        }
        if let Some(all) = list["warnings"].as_array_mut() {
            all.extend(warnings.into_iter().map(Value::from));
        }
    }
    Ok(written)
}

/// A page read from a scan's spans: its pictures, and each span's picture and middle on the sheet
/// (mm from the lower-left).
struct Scanned {
    page: u32,
    pictures: Vec<PagePicture>,
    named: Vec<(u32, [f64; 2])>,
}

/// Slack when asking whether a picture holds a row's box, millimetres on the sheet.
const HOLDS_SLACK_MM: f64 = 0.5;

/// Which of a page's pictures a scan row was read off, and the pixels to crop from it: the one
/// its spans name (`named`: each span's picture and middle on the sheet), else the smallest
/// picture whose place on the sheet holds the row's box (a detail pasted over a scan is the one
/// on top); and the box grown by [`CROP_MARGIN_MM`] in that picture's pixels `[x0, y0, x1, y1]`.
/// `area` is the row's box as page fractions from the top-left.
fn crop_rect(pictures: &[PagePicture], area: [f64; 4], named: &[(u32, [f64; 2])]) -> Result<(usize, [f64; 4]), String> {
    let first = pictures.first().ok_or("the page has no picture")?;
    let (w, h) = (first.width_mm, first.height_mm);
    // The row's box in sheet mm from the lower-left.
    let (bx0, by0, bx1, by1) = (area[0] * w, (1.0 - area[3]) * h, area[2] * w, (1.0 - area[1]) * h);
    let mut best: Option<(usize, f64)> = None;
    for (k, pic) in pictures.iter().enumerate() {
        let m = pic.to_sheet_mm;
        let (pw, ph) = (f64::from(pic.width_px), f64::from(pic.height_px));
        let pts = [[0.0, 0.0], [pw, 0.0], [pw, ph], [0.0, ph]].map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
        let lo = |i: usize| pts.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
        let hi = |i: usize| pts.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
        let holds = lo(0) <= bx0 + HOLDS_SLACK_MM && hi(0) >= bx1 - HOLDS_SLACK_MM && lo(1) <= by0 + HOLDS_SLACK_MM && hi(1) >= by1 - HOLDS_SLACK_MM;
        let size = (hi(0) - lo(0)) * (hi(1) - lo(1));
        if holds && size.is_finite() && best.is_none_or(|(_, s)| size < s) {
            best = Some((k, size));
        }
    }
    // The pictures the row's own spans name, when they agree on one.
    let inside =
        |p: [f64; 2]| p[0] >= bx0 - HOLDS_SLACK_MM && p[0] <= bx1 + HOLDS_SLACK_MM && p[1] >= by0 - HOLDS_SLACK_MM && p[1] <= by1 + HOLDS_SLACK_MM;
    let mut names = named.iter().filter(|(_, at)| inside(*at)).map(|(n, _)| *n);
    let own = names.next().filter(|n| names.all(|m| m == *n)).and_then(|n| pictures.iter().position(|p| p.picture == n));
    let k = match (own, best) {
        (Some(k), _) => k,
        (None, Some((k, _))) => k,
        (None, None) => return Err("no picture on its page holds its box".to_owned()),
    };
    let m = pictures[k].to_sheet_mm;
    let det = m[0] * m[3] - m[1] * m[2];
    if !(det.abs() > 1e-12) {
        return Err(format!("picture {} is drawn flat", pictures[k].picture));
    }
    let to_px = |x: f64, y: f64| {
        let (x, y) = (x - m[4], y - m[5]);
        [(m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det]
    };
    let (gx0, gy0, gx1, gy1) = (bx0 - CROP_MARGIN_MM, by0 - CROP_MARGIN_MM, bx1 + CROP_MARGIN_MM, by1 + CROP_MARGIN_MM);
    let px = [to_px(gx0, gy0), to_px(gx1, gy0), to_px(gx1, gy1), to_px(gx0, gy1)];
    let lo = |i: usize| px.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
    let hi = |i: usize| px.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
    Ok((k, [lo(0), lo(1), hi(0), hi(1)]))
}

#[cfg(test)]
mod tests {
    use super::{crop_rect, part_from_file};
    use solidcraft_engine::io::print_read::PagePicture;

    /// A picture `w` x `h` pixels at `scale` mm a pixel, its top-left corner at sheet mm `at`
    /// (y up), on a 200 x 100 mm sheet.
    fn picture(picture: u32, w: u32, h: u32, scale: f64, at: [f64; 2]) -> PagePicture {
        PagePicture {
            page: 1,
            picture,
            format: "png",
            bytes: Vec::new(),
            width_px: w,
            height_px: h,
            to_sheet_mm: [scale, 0.0, 0.0, -scale, at[0], at[1]],
            width_mm: 200.0,
            height_mm: 100.0,
            short_rows: 0,
        }
    }

    /// A row read off a detail pasted over the scan is cropped from the detail; a row elsewhere
    /// from the scan; a box no picture holds gets a reason, not a crop.
    #[test]
    fn a_scan_row_is_cropped_from_the_picture_it_was_read_off() {
        let pictures = [picture(1, 400, 200, 0.5, [0.0, 100.0]), picture(2, 100, 50, 0.4, [120.0, 80.0])];
        // Detail: x 120..160 mm, y 60..80 mm up = 0.2..0.4 down as a page fraction.
        let (k, rect) = crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[]).unwrap();
        assert_eq!(k, 1);
        // 130..150 mm grown by 3 mm, in the detail's 0.4 mm pixels from x 120 mm.
        assert!((rect[0] - 17.5).abs() < 1e-9 && (rect[2] - 82.5).abs() < 1e-9, "{rect:?}");
        assert!((rect[1] - 5.0).abs() < 1e-9 && (rect[3] - 45.0).abs() < 1e-9, "{rect:?}");
        let (k, rect) = crop_rect(&pictures, [0.1, 0.6, 0.2, 0.7], &[]).unwrap();
        assert_eq!(k, 0);
        assert!((rect[0] - 34.0).abs() < 1e-9 && (rect[1] - 114.0).abs() < 1e-9, "{rect:?}");
        let small = [picture(1, 100, 50, 0.4, [120.0, 80.0])];
        assert!(crop_rect(&small, [0.1, 0.6, 0.2, 0.7], &[]).unwrap_err().contains("no picture"));
        assert!(crop_rect(&[], [0.1, 0.6, 0.2, 0.7], &[]).is_err());
        let mut flat = picture(1, 400, 200, 0.5, [0.0, 100.0]);
        flat.to_sheet_mm = [0.5, 0.0, 0.5, 0.0, 0.0, 0.0];
        assert!(crop_rect(&[flat], [0.1, 0.6, 0.2, 0.7], &[]).is_err());
        // A span read off the big scan where the detail also sits: the picture it names wins.
        let (k, _) = crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[(1, [140.0, 70.0])]).unwrap();
        assert_eq!(k, 0);
        // Spans that disagree, or name a picture the page lacks, fall back to the smallest.
        assert_eq!(crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[(1, [140.0, 70.0]), (2, [135.0, 70.0])]).unwrap().0, 1);
        assert_eq!(crop_rect(&pictures, [0.65, 0.25, 0.75, 0.35], &[(9, [140.0, 70.0])]).unwrap().0, 1);
    }

    #[test]
    fn a_prints_name_gives_its_part_and_revision() {
        assert_eq!(part_from_file("2-15634_Rev_C.pdf"), ("2-15634".to_owned(), Some("C".to_owned())));
        assert_eq!(part_from_file("104082-4772-0033_REV_02.PDF"), ("104082-4772-0033".to_owned(), Some("02".to_owned())));
        assert_eq!(part_from_file("plate.pdf"), ("plate".to_owned(), None));
        assert_eq!(part_from_file("_Rev_A.pdf"), ("_Rev_A".to_owned(), None));
    }
}
