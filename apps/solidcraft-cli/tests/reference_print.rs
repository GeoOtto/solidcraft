//! `solidcraft-cli reference-print`: a basic reference print of a part that has none, made from
//! its model with no window, and never written over a print that exists.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use solidcraft_engine::Session;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("solidcraft-reference-print-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    /// A design saved here as `name`: `commands` run in order on an empty one.
    fn design(&self, name: &str, commands: &[(&str, Value)]) -> String {
        let mut s = Session::default();
        for (id, p) in commands {
            s.execute(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
        }
        let path = self.path(name);
        s.execute("file.save", &json!({"path": path})).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn print(model: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_solidcraft-cli")).arg("reference-print").arg(model).args(args).output().unwrap()
}

fn report(output: &Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stdout)))
}

/// A 60 x 40 x 20 mm block: its print has the three overall sizes in both units, inches first, the
/// title block's fields as given, and the Keywords mark that tells it from a customer's print.
#[test]
fn a_block_gets_a_print_with_its_overall_sizes_in_both_units() {
    let scratch = Scratch::new();
    let model = scratch.design("Block.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20}))]);
    let pdf = scratch.path("P-100_Rev_B_Reference_Print.pdf");
    let made = report(&print(
        &model,
        &[
            "--out",
            &pdf,
            "--part",
            "P-100",
            "--rev",
            "B",
            "--name",
            "BLOCK",
            "--material",
            "6061-T6",
            "--customer",
            "ABC1",
            "--work-order",
            "26-0001",
            "--date",
            "12/07/2026",
        ],
    ));
    assert_eq!(made["drawing"], "P-100 Rev B Reference Print");
    assert_eq!(made["overall_mm"], json!([60.0, 40.0, 20.0]));
    let texts: Vec<&str> = made["dimensions"].as_array().unwrap().iter().map(|d| d["text"].as_str().unwrap_or("left out")).collect();
    assert_eq!(texts, ["2.362 [60.00]", "0.787 [20.00]", "1.575 [40.00]"], "width and height on the front view, depth on the top view");
    assert_eq!(made["notes"], json!([]));

    let bytes = std::fs::read(&pdf).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Keywords (reference print)"), "the mark a filing tool reads");
    assert!(!text.contains("PROVENANCE"), "no stamp line: the print is not a record of a saved design");
}

/// Millimetres first when asked, and a caller's own Keywords mark.
#[test]
fn units_and_keywords_are_the_callers_to_choose() {
    let scratch = Scratch::new();
    let model = scratch.design("Block.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20}))]);
    let pdf = scratch.path("Metric.pdf");
    let made = report(&print(&model, &["--out", &pdf, "--units", "mm", "--keywords", "shop reference print"]));
    assert_eq!(made["dimensions"][0]["text"], "60.00 [2.362]");
    assert_eq!(made["drawing"], "Block Reference Print", "named for the file when no part number is given");
    assert!(String::from_utf8_lossy(&std::fs::read(&pdf).unwrap()).contains("/Keywords (shop reference print)"));
}

/// A round bar: its size across is its diameter, read off the cylinder and signed Ø, and the
/// overall size the title block shows is whole. A part whose longest side is not along X is turned
/// so that side runs across the sheet.
#[test]
fn a_round_part_keeps_its_overall_size_where_a_view_cannot_show_it() {
    let scratch = Scratch::new();
    let model = scratch.design("Bar.sc", &[("solid.cylinder", json!({"radius": 10, "height": 50}))]);
    let pdf = scratch.path("Bar.pdf");
    let made = report(&print(&model, &["--out", &pdf]));
    assert_eq!(made["overall_mm"], json!([20.0, 20.0, 50.0]));
    let dimensions = made["dimensions"].as_array().unwrap();
    assert_eq!(dimensions.len(), 3);
    assert!(dimensions.iter().all(|d| d.get("left_out").is_none()), "{made}");
    assert!(dimensions[1..].iter().all(|d| d["text"] == "\u{d8}0.787 [20.00]"), "{made}");
    assert_eq!(
        (&dimensions[0]["direction"], &dimensions[0]["text"]),
        (&json!("horizontal"), &json!("1.969 [50.00]")),
        "it stands along Z in the model and lies across the sheet, its length between its two flat ends: {made}"
    );
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
}

/// A print that exists is never written over, and a file that is not a PDF is never the output.
#[test]
fn an_existing_print_is_left_as_it_is() {
    let scratch = Scratch::new();
    let model = scratch.design("Block.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20}))]);
    let pdf = scratch.path("Customer print.pdf");
    std::fs::write(&pdf, b"the customer's own print").unwrap();
    let refused = print(&model, &["--out", &pdf]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("exists already and is left as it is"), "{}", String::from_utf8_lossy(&refused.stderr));
    assert_eq!(std::fs::read(&pdf).unwrap(), b"the customer's own print");

    let wrong = print(&model, &["--out", &scratch.path("Print.svg")]);
    assert!(!wrong.status.success() && String::from_utf8_lossy(&wrong.stderr).contains("--out is a .pdf file"));
    let units = print(&model, &["--out", &scratch.path("Print.pdf"), "--units", "furlongs"]);
    assert!(!units.status.success() && !std::path::Path::new(&scratch.path("Print.pdf")).exists());
}

/// Holes get a callout each kind, on the view that looks along them: two through holes from the top
/// are counted together, a blind hole in the front face gives its depth, and the switch leaves
/// them all off.
#[test]
fn holes_are_called_out_once_a_kind_on_the_view_that_looks_along_them() {
    let scratch = Scratch::new();
    let through = |x: f64| ("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let model = scratch.design(
        "Drilled.sc",
        &[
            ("solid.box", json!({"length": 60, "width": 40, "height": 20})),
            through(15.0),
            through(45.0),
            ("solid.cylinder", json!({"radius": 3, "height": 8, "base": [30, 0, 10], "axis": [0, 1, 0], "operation": "cut"})),
        ],
    );
    let made = report(&print(&model, &["--out", &scratch.path("Drilled.pdf")]));
    let callouts: Vec<(&str, &str, u64)> = made["holes"]["callouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            assert!(c.get("left_out").is_none() && c.get("no_leader").is_none(), "{made}");
            (c["view"].as_str().unwrap(), c["text"].as_str().unwrap(), c["count"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(callouts.len(), 2, "{made}");
    assert!(callouts.contains(&("Above Front", "2X \u{d8}0.394 [10.00] THRU", 2)), "{made}");
    assert!(callouts.contains(&("Front", "\u{d8}0.236 [6.00] x 0.315 [8.00] DEEP", 1)), "{made}");
    assert_eq!(made["holes"]["not_shown"], 0);

    // Each hole has a row on the first sheet, from the lower-left corner of the view it is called
    // out on: the top view across X and up Y, the front view across X and up Z.
    let tag_of = |view: &str| made["holes"]["callouts"].as_array().unwrap().iter().find(|c| c["view"] == view).unwrap()["tag"].as_str().unwrap();
    let (top, front) = (tag_of("Above Front"), tag_of("Front"));
    assert_ne!(top, front);
    let table = &made["holes"]["table"];
    assert_eq!(table["blocks"], 1, "{made}");
    let rows: Vec<(String, f64, f64)> = table["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["tag"].as_str().unwrap().to_owned(), row["x_mm"].as_f64().unwrap(), row["y_mm"].as_f64().unwrap()))
        .collect();
    let at = |tag: String| rows.iter().find(|row| row.0 == tag).map(|row| [row.1, row.2]).unwrap();
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
    assert_eq!(rows.len(), 3, "{made}");
    assert!(near(at(format!("{top}1")), [15.0, 20.0]) && near(at(format!("{top}2")), [45.0, 20.0]), "{made}");
    assert!(near(at(format!("{front}1")), [30.0, 10.0]), "{made}");

    // Each view with holes gets their centre marks and ordinate sizes from that same corner,
    // across and up, one size a hole.
    let views = made["holes"]["views"].as_array().unwrap();
    let on = |label: &str| views.iter().find(|v| v["view"] == label).unwrap_or_else(|| panic!("{made}"));
    // The two through holes sit in line across: one size up for both.
    for (label, across, up) in [("Above Front", 2, 1), ("Front", 1, 1)] {
        let v = on(label);
        assert!(v.get("ordinates_left_out").is_none() && v.get("centre_marks_left_out").is_none(), "{v}");
        assert_eq!(v["ordinates"], json!([{"direction": "horizontal", "count": across}, {"direction": "vertical", "count": up}]), "{v}");
    }

    // A rounded corner is no corner of the part: that view's holes are measured in the table
    // only, from a cross marking the box's corner; the front view still finds its corner.
    let rounded = scratch.design(
        "Rounded.sc",
        &[
            ("solid.box", json!({"length": 60, "width": 40, "height": 20})),
            through(15.0),
            through(45.0),
            ("solid.cylinder", json!({"radius": 3, "height": 8, "base": [30, 0, 10], "axis": [0, 1, 0], "operation": "cut"})),
            ("solid.fillet", json!({"edges": [[0, 0, 10]], "radius": 5})),
        ],
    );
    let made = report(&print(&rounded, &["--out", &scratch.path("Rounded.pdf")]));
    let views = made["holes"]["views"].as_array().unwrap();
    let on = |label: &str| views.iter().find(|v| v["view"] == label).unwrap_or_else(|| panic!("{made}"));
    assert!(on("Above Front")["ordinates_left_out"].as_str().is_some_and(|why| why.contains("no corner of the part")), "{made}");
    assert!(on("Front")["ordinates"].is_array(), "{made}");

    let plain = report(&print(&model, &["--out", &scratch.path("Plain.pdf"), "--no-hole-sizes"]));
    assert_eq!(plain["holes"], json!({"callouts": [], "not_shown": 0, "table": null}));
}

/// A print made here reads back as numbered callouts with their values in both units: the reader
/// of customers' prints (print-callouts) tried on a print whose every callout is known.
#[test]
fn a_reference_print_reads_back_as_numbered_callouts() {
    let scratch = Scratch::new();
    let through = |x: f64| ("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let model = scratch.design("Drilled.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20})), through(15.0), through(45.0)]);
    let pdf = scratch.path("Drilled.pdf");
    report(&print(&model, &["--out", &pdf]));
    let read = report(&Command::new(env!("CARGO_BIN_EXE_solidcraft-cli")).arg("print-callouts").arg(&pdf).output().unwrap());
    assert_eq!(read["pages"][0]["scan"], false, "{read}");
    let callouts = read["callouts"].as_array().unwrap();
    let numbers: Vec<u64> = callouts.iter().map(|c| c["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, (1..=callouts.len() as u64).collect::<Vec<_>>());
    let hole = callouts.iter().find(|c| c["kind"] == "hole").unwrap_or_else(|| panic!("{read}"));
    assert_eq!(hole["count"], 2, "{hole}");
    assert_eq!(hole["value"], 0.394);
    assert_eq!(hole["bracketed"], 10.0);
    assert_eq!(hole["thru"], true);
    assert_eq!(hole["diameter_sign"], true);
    // The overall sizes are dimensions in both units.
    let dims: Vec<(f64, f64)> = callouts
        .iter()
        .filter(|c| c["kind"] == "dimension" && c["bracketed"].is_number())
        .map(|c| (c["value"].as_f64().unwrap(), c["bracketed"].as_f64().unwrap()))
        .collect();
    for (inch, mm) in [(2.362, 60.0), (1.575, 40.0), (0.787, 20.0)] {
        assert!(dims.contains(&(inch, mm)), "{inch} [{mm}] not read: {read}");
    }

    // With the model, each one is matched to the size it calls out, in the unit the brackets tell.
    let matched =
        report(&Command::new(env!("CARGO_BIN_EXE_solidcraft-cli")).arg("print-callouts").arg(&pdf).args(["--model", &model]).output().unwrap());
    assert_eq!(matched["match"]["units"], "in", "{matched}");
    assert_eq!(matched["match"]["units_from"], "bracketed");
    let status = |number: &Value| matched["match"]["rows"].as_array().unwrap().iter().find(|r| r["number"] == *number).unwrap()["status"].clone();
    assert_eq!(status(&hole["number"]), "matched", "{matched}");
    // The overall sizes; the hole table's X and Y are places, not sizes of the part.
    for c in callouts.iter().filter(|c| {
        c["kind"] == "dimension" && c["lines"].as_array().is_some_and(|l| l.len() == 1 && l[0].as_str().is_some_and(|t| t.matches('[').count() == 1))
    }) {
        assert_eq!(status(&c["number"]), "matched", "{c}: {matched}");
    }
    // Nothing from the border or the title block is taken as a size.
    for c in callouts.iter().filter(|c| c["place"] != "drawing") {
        assert_eq!(status(&c["number"]), "not_a_size", "{c}: {matched}");
    }
    assert!(callouts.iter().all(|c| !(c["kind"] == "dimension" && c["value"] == 1.0)), "a hole tag read as a size: {read}");

    // The numbered feature list: one row a drawing callout, nothing from the title block.
    let list_path = scratch.path("Drilled_REVA.features.json");
    let run_list = || {
        Command::new(env!("CARGO_BIN_EXE_solidcraft-cli"))
            .arg("print-callouts")
            .arg(&pdf)
            .args(["--model", &model, "--rev", "A", "--features-out", &list_path])
            .output()
            .unwrap()
    };
    let saved = report(&run_list());
    assert_eq!(saved["features"]["suggested_name"], "Drilled_REVA.features.json", "{saved}");
    let list: Value = serde_json::from_str(&std::fs::read_to_string(&list_path).unwrap()).unwrap();
    assert_eq!(list["format"], "solidcraft-feature-list");
    assert_eq!(list["version"], 1);
    assert_eq!(list["units"], "in");
    assert_eq!(list["part"]["number"], "Drilled");
    assert_eq!(list["part"]["revision"], "A");
    assert_eq!(list["print"]["sha256"].as_str().map(str::len), Some(64));
    let rows = list["features"].as_array().unwrap();
    assert!(!rows.is_empty() && rows.len() <= callouts.iter().filter(|c| c["place"] == "drawing").count(), "{list}");
    let numbers: Vec<u64> = rows.iter().map(|r| r["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, (1..=rows.len() as u64).collect::<Vec<_>>());
    let hole = rows.iter().find(|r| r["kind"] == "diameter" && r["count"] == 2).unwrap_or_else(|| panic!("{list}"));
    assert_eq!(hole["nominal"], 0.394, "{hole}");
    assert_eq!(hole["status"], "confirmed", "{hole}");
    assert_eq!(hole["in_tolerance"], true, "{hole}");
    assert!((hole["model_value"].as_f64().unwrap() - 10.0 / 25.4).abs() < 1e-5, "{hole}");
    assert_eq!(hole["accepted_by_person"], false);
    assert_eq!(hole["source"], "text");
    let area: Vec<f64> = hole["print"]["box"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert!(area.iter().all(|v| (0.0..=1.0).contains(v)) && area[0] < area[2] && area[1] < area[3], "{hole}");
    for r in rows.iter().filter(|r| r["kind"] == "linear" && r["nominal"] == 2.362) {
        assert_eq!(r["status"], "confirmed", "{r}");
    }
    // Never written over.
    let again = run_list();
    assert!(!again.status.success(), "the list was written over");
}

/// A print's biggest picture comes out for reading as a scan (here a reference print's logo), as
/// PNG beside the name asked for, with where its pixels sit, and never over a file.
#[test]
fn a_prints_picture_comes_out_for_reading() {
    let scratch = Scratch::new();
    let model = scratch.design("Block.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20}))]);
    let logo = scratch.path("logo.png");
    image::RgbImage::from_fn(8, 4, |x, _| if x < 4 { image::Rgb([200, 30, 30]) } else { image::Rgb([30, 30, 200]) }).save(&logo).unwrap();
    let pdf = scratch.path("Block.pdf");
    report(&print(&model, &["--out", &pdf, "--logo", &logo]));
    let picture_out =
        |out: &str| Command::new(env!("CARGO_BIN_EXE_solidcraft-cli")).arg("print-callouts").arg(&pdf).args(["--picture-out", out]).output().unwrap();
    let all = report(&picture_out(&scratch.path("page1.picture")));
    assert_eq!(all["page"], 1, "{all}");
    let got = all["pictures"][0].clone();
    assert_eq!((got["picture"].as_u64(), got["format"].as_str()), (Some(1), Some("png")), "{got}");
    let file = got["file"].as_str().unwrap();
    assert!(file.ends_with("page1.png"), "{got}");
    let img = image::open(file).unwrap().to_rgb8();
    assert_eq!((img.width(), img.height()), (got["width_px"].as_u64().unwrap() as u32, got["height_px"].as_u64().unwrap() as u32));
    let m: Vec<f64> = got["to_sheet_mm"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    // The picture's top-left sits on the sheet, its rows run down the sheet.
    assert!(m[4] > 0.0 && m[4] < got["width_mm"].as_f64().unwrap() && m[5] > 0.0 && m[5] < got["height_mm"].as_f64().unwrap() && m[3] < 0.0, "{got}");
    // Written once: the same name again is refused and the file stays.
    assert!(!picture_out(&scratch.path("page1.picture")).status.success());
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_solidcraft-cli"))
            .arg("print-callouts")
            .arg(&pdf)
            .args(["--picture-out", &scratch.path("p"), "--page", "x"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

/// A one-page 200 x 100 pt PDF with no text that draws one 8-bit gray picture over the page: a
/// scan as the reader sees one. Built by hand, its cross-reference table counted here.
fn scan_pdf(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    scan_pdf_of(&[(width, height, pixels, "200 0 0 100 0 0")])
}

/// An image-only 200 x 100 pt page drawing each gray picture `(width, height, pixels, cm)`.
fn scan_pdf_of(pictures: &[(u32, u32, &[u8], &str)]) -> Vec<u8> {
    let content: String = pictures.iter().enumerate().map(|(k, p)| format!("q {} cm /Im{} Do Q ", p.3, k + 1)).collect();
    let names: String = (0..pictures.len()).map(|k| format!("/Im{} {} 0 R ", k + 1, k + 5)).collect();
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /XObject << {names}>> >> /Contents 4 0 R >>").into_bytes(),
    ];
    let mut stream = |dict: String, data: &[u8]| {
        let mut o = format!("{dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        objects.push(o);
    };
    stream("<<".to_owned(), content.as_bytes());
    for (width, height, pixels, _) in pictures {
        stream(format!("<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceGray /BitsPerComponent 8"), pixels);
    }
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        pdf.extend_from_slice(o);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    pdf
}

/// A scan's spans, as the assistant reads them off its picture, become callouts and feature
/// rows marked as read from a scan, each with a crop of the picture beside the list.
#[test]
fn a_scans_spans_become_scan_rows_with_their_crops() {
    let scratch = Scratch::new();
    let through = |x: f64| ("solid.cylinder", json!({"radius": 5, "height": 20, "base": [x, 20, 0], "axis": [0, 0, 1], "operation": "cut"}));
    let model = scratch.design("Drilled.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20})), through(15.0), through(45.0)]);
    // 400 x 200 pixels over 200 x 100 pt: 2 pixels a point.
    let pdf = scratch.path("Scan_Rev_A.pdf");
    std::fs::write(&pdf, scan_pdf(400, 200, &vec![200u8; 400 * 200])).unwrap();
    let spans = scratch.path("spans.json");
    let span = |text: &str, x: f64, y: f64| json!({"page": 1, "text": text, "box_px": [[x, y], [x + 80.0, y + 14.0]]});
    std::fs::write(&spans, json!({"spans": [span("2X \u{00D8}.394 THRU", 40.0, 40.0), span("2.362", 220.0, 120.0)]}).to_string()).unwrap();
    let list = scratch.path("list.json");
    let cli = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_solidcraft-cli"))
            .arg("print-callouts")
            .arg(&pdf)
            .args(["--scan-spans", &spans])
            .args(extra)
            .output()
            .unwrap()
    };
    let read = report(&cli(&["--model", &model, "--features-out", &list]));
    assert_eq!(read["pages"][0]["read_from_scan"], true, "{read}");
    assert!(read["callouts"].as_array().unwrap().iter().all(|c| c["scan"] == true), "{read}");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
    let rows = saved["features"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{saved}");
    for row in rows {
        assert_eq!((row["source"].as_str(), row["status"].as_str()), (Some("scan"), Some("needs_review")), "{row}");
        let name = row["picture"].as_str().unwrap_or_else(|| panic!("{row}"));
        assert_eq!(name, format!("scan-p1-F{}.png", row["number"]));
        let crop = image::open(scratch.path(name)).unwrap();
        assert!(crop.width() > 0 && crop.width() < 400 && crop.height() < 200, "{name}: {}x{}", crop.width(), crop.height());
    }
    assert!(
        !saved["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("picture of the print with no text"))),
        "{saved}"
    );
    // A spans file for a page with text of its own, or with a span off the picture, is refused.
    std::fs::write(&spans, json!({"spans": [{"page": 1, "text": "1.0", "box_px": [[390.0, 190.0], [460.0, 210.0]]}]}).to_string()).unwrap();
    assert!(!cli(&[]).status.success());
}

/// A row read off a detail pasted over the scan is cropped from the detail's own pixels, not the
/// scan's, and the list says nothing is missing.
#[test]
fn a_scan_rows_crop_comes_from_the_picture_it_was_read_off() {
    let scratch = Scratch::new();
    let model = scratch.design("Block.sc", &[("solid.box", json!({"length": 60, "width": 40, "height": 20}))]);
    let pdf = scratch.path("Detail_Rev_A.pdf");
    let (light, dark) = (vec![230u8; 400 * 200], vec![10u8; 60 * 40]);
    std::fs::write(&pdf, scan_pdf_of(&[(400, 200, &light, "200 0 0 100 0 0"), (60, 40, &dark, "60 0 0 40 120 20")])).unwrap();
    let spans = scratch.path("spans.json");
    let spans_json = json!({"spans": [
        {"page": 1, "text": "2X \u{00D8}.394 THRU", "box_px": [[40.0, 40.0], [120.0, 54.0]]},
        {"page": 1, "picture": 2, "text": "1.250", "box_px": [[10.0, 12.0], [50.0, 26.0]]},
    ]});
    std::fs::write(&spans, spans_json.to_string()).unwrap();
    let list = scratch.path("list.json");
    let out = Command::new(env!("CARGO_BIN_EXE_solidcraft-cli"))
        .arg("print-callouts")
        .arg(&pdf)
        .args(["--scan-spans", &spans, "--model", &model, "--features-out", &list])
        .output()
        .unwrap();
    report(&out);
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
    let rows = saved["features"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{saved}");
    let mean = |row: &Value| {
        let name = row["picture"].as_str().unwrap_or_else(|| panic!("no crop: {row}"));
        let crop = image::open(scratch.path(name)).unwrap().to_luma8();
        crop.pixels().map(|p| f64::from(p.0[0])).sum::<f64>() / f64::from(crop.width() * crop.height())
    };
    let mut means: Vec<f64> = rows.iter().map(mean).collect();
    means.sort_by(f64::total_cmp);
    assert!(means[0] < 20.0 && means[1] > 220.0, "one crop from each picture: {means:?}");
    assert!(!saved["warnings"].as_array().into_iter().flatten().any(|w| w.as_str().is_some_and(|w| w.contains("no picture crop"))), "{saved}");
}
