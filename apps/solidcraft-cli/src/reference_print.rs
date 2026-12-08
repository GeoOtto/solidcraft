//! `solidcraft-cli reference-print`: a basic reference print of a part that has none, from its
//! model alone and with no window. One sheet: the front, top and right views in third angle, an
//! isometric view, the part's overall sizes, and a title block that says it was made from the
//! model. Every step is a drawing command anyone can run (`drawing.create`, `drawing.sheet.set`,
//! `drawing.dimension.add`, `drawing.export`); this is only their order.
//!
//! It never writes over a file: a print that exists, a customer's above all, stays as it is.

use serde_json::{Value, json};
use solidcraft_engine::Session;

/// The title block a print gets when `--title-block` names no other.
const BLOCK: &str = include_str!("reference_print_block.json");
/// 11 x 17 in, the default sheet.
const SHEET_MM: [f64; 2] = [279.4, 431.8];
const MM_PER_INCH: f64 = 25.4;

const VALUED: &[&str] = &[
    "--out",
    "--part",
    "--rev",
    "--name",
    "--material",
    "--customer",
    "--work-order",
    "--date",
    "--company",
    "--logo",
    "--title-block",
    "--keywords",
    "--units",
    "--json-out",
];

/// The command's usage, from the same lines the top-level usage lists.
fn usage() -> String {
    crate::command_usage("reference-print", &[])
}

/// Which unit a print's sizes lead with; the other follows in square brackets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Units {
    Inch,
    Mm,
}

impl Units {
    fn parse(text: Option<&str>) -> Result<Self, String> {
        match text {
            None | Some("in") => Ok(Self::Inch),
            Some("mm") => Ok(Self::Mm),
            Some(other) => Err(format!("reference-print: --units is in or mm, not `{other}`")),
        }
    }

    /// `2.362 [60.00]`, or `60.00 [2.362]`.
    fn dual(self, mm: f64) -> String {
        let (inch, mm) = (format!("{:.3}", mm / MM_PER_INCH), format!("{mm:.2}"));
        match self {
            Self::Inch => format!("{inch} [{mm}]"),
            Self::Mm => format!("{mm} [{inch}]"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Inch => "INCH [MM]",
            Self::Mm => "MM [INCH]",
        }
    }

    /// The three sizes, the largest first, on a line for each unit.
    fn overall(self, mut sizes_mm: [f64; 3]) -> String {
        sizes_mm.sort_by(|a, b| b.total_cmp(a));
        let line = |scale: f64, decimals: usize, unit: &str| {
            let sizes: Vec<String> = sizes_mm.iter().map(|size| format!("{:.decimals$}", size / scale)).collect();
            format!("{} {unit}", sizes.join(" x "))
        };
        let (inch, mm) = (line(MM_PER_INCH, 3, "IN"), line(1.0, 2, "MM"));
        match self {
            Self::Inch => format!("{inch}\n{mm}"),
            Self::Mm => format!("{mm}\n{inch}"),
        }
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    crate::known_args("reference-print", args, VALUED, &[], true)?;
    let json_out = crate::json_out(args)?;
    let model = crate::positional(args).ok_or_else(usage)?;
    let out = crate::flag(args, "--out").ok_or_else(usage)?;
    let units = Units::parse(crate::flag(args, "--units"))?;
    if !std::path::Path::new(out).extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        return Err(format!("reference-print: --out is a .pdf file, not `{out}`"));
    }
    // Before anything is opened: an existing print is never replaced, whatever made it.
    if std::path::Path::new(out).exists() {
        return Err(format!("reference-print: {out} exists already and is left as it is; give another --out, or move that file first"));
    }
    let block: Value = match crate::flag(args, "--title-block") {
        Some(path) => crate::read_json(path)?,
        None => serde_json::from_str(BLOCK).map_err(|e| format!("reference-print: the built-in title block: {e}"))?,
    };
    crate::install_renderer();
    let mut s = crate::load(model)?;
    let report = print(&mut s, args, model, out, units, &block)?;
    crate::print_json(&report, json_out)
}

/// The largest body's name and every body's box together, `[x, y, z]` sizes in mm.
fn bodies(s: &mut Session) -> Result<(String, [f64; 3]), String> {
    let measured = s.execute("inspect.measure", &json!({})).map_err(|e| e.to_string())?;
    let mut all: Option<([f64; 3], [f64; 3])> = None;
    let mut largest: Option<(f64, String)> = None;
    for body in measured["bodies"].as_array().into_iter().flatten() {
        let corner = |key: &str| -> Option<[f64; 3]> {
            let at = body["bbox"][key].as_array()?;
            Some([at.first()?.as_f64()?, at.get(1)?.as_f64()?, at.get(2)?.as_f64()?])
        };
        let (Some(name), Some(min), Some(max)) = (body["name"].as_str(), corner("min"), corner("max")) else { continue };
        let volume: f64 = (0..3).map(|i| max[i] - min[i]).product();
        if largest.as_ref().is_none_or(|(most, _)| volume > *most) {
            largest = Some((volume, name.to_owned()));
        }
        all = Some(match all {
            Some((low, high)) => (std::array::from_fn(|i| low[i].min(min[i])), std::array::from_fn(|i| high[i].max(max[i]))),
            None => (min, max),
        });
    }
    match (largest, all) {
        // To a millionth of a millimetre: a box's corners carry the last bits of the kernel's arithmetic.
        (Some((_, name)), Some((low, high))) => Ok((name, std::array::from_fn(|i| ((high[i] - low[i]) * 1e6).round() / 1e6))),
        _ => Err("reference-print: the model has no body to draw".into()),
    }
}

/// The front view of a part whose longest side is not along X, turned so that side runs across the
/// sheet: none for a part that lies along X already, which keeps the model's own front. A part
/// standing along Z is laid down with the smaller of its other two sides up the sheet.
fn lying_down(sizes: [f64; 3]) -> Option<Value> {
    let [x, y, z] = sizes;
    // A side counts as longer only past the last bits of the kernel's arithmetic.
    let longer = |a: f64, b: f64| a > b + 1e-6;
    if longer(z, x) && !longer(y, z) {
        // Across: +Z. Up: +Y, or +X when that is the smaller. The line of sight is up x across.
        Some(if longer(y, x) { json!({"direction": [0, -1, 0], "up": [1, 0, 0]}) } else { json!({"direction": [1, 0, 0], "up": [0, 1, 0]}) })
    } else if longer(y, x) {
        // Across: +Y, with the model's own up.
        Some(json!({"direction": [-1, 0, 0], "up": [0, 0, 1]}))
    } else {
        None
    }
}

/// The drawing made, filled in and written to `out`: `{pdf, drawing, part_number, revision,
/// overall_mm, dimensions: [{view, direction, text} | {view, direction, left_out}], notes}`.
fn print(s: &mut Session, args: &[String], model: &str, out: &str, units: Units, block: &Value) -> Result<Value, String> {
    let given = |name: &str| crate::flag(args, name).map(str::trim).filter(|text| !text.is_empty());
    let (body, sizes) = bodies(s)?;
    let stem = std::path::Path::new(model).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let part = given("--part").unwrap_or(&stem);
    let name = match given("--rev") {
        Some(rev) => format!("{part} Rev {rev} Reference Print"),
        None => format!("{part} Reference Print"),
    };
    let mut exec = |cmd: &str, p: Value| s.execute(cmd, &p).map_err(|e| format!("reference-print: {cmd}: {e}"));
    let length_units = if units == Units::Inch { "in" } else { "mm" };
    let paper = json!({"size": {"custom": {"sides_mm": SHEET_MM}}, "orientation": "landscape"});
    let created = exec("drawing.create", json!({"name": name, "units": length_units, "first_sheet_paper": paper}))?;
    let sheet_id = created["sheets"][0]["id"].clone();
    // The title block first, so the views are fitted to the room it leaves.
    exec("drawing.sheet.set", json!({"sheet": sheet_id, "title_block": block}))?;
    let mut standard = json!({"sheet": sheet_id});
    if let Some(view) = lying_down(sizes) {
        standard["view"] = view;
    }
    exec("drawing.view.standard", standard)?;
    let drawing = exec("drawing.inspect", json!({}))?;
    let sheet = drawing["sheets"][0].clone();

    let cells: Vec<&str> = block["cells"].as_array().into_iter().flatten().filter_map(|cell| cell["name"].as_str()).collect();
    let mut notes = Vec::new();
    if let Some(logo) = given("--logo") {
        if cells.contains(&"logo") {
            exec("drawing.title_block.logo", json!({"cell": "logo", "file": logo}))?;
        } else {
            notes.push("the title block has no `logo` cell: --logo was left out".to_owned());
        }
    }
    let mut properties = serde_json::Map::new();
    for (key, flag) in
        [("part_number", "--part"), ("revision", "--rev"), ("description", "--name"), ("material", "--material"), ("organization", "--company")]
    {
        if let Some(text) = given(flag) {
            properties.insert(key.to_owned(), json!(text));
        }
    }
    if !properties.contains_key("part_number") && !stem.is_empty() {
        properties.insert("part_number".to_owned(), json!(stem));
    }
    if !properties.is_empty() {
        exec("drawing.properties.set", json!({"values": properties}))?;
    }
    // What the design keeps no property for is written into its cell, where the block has one.
    let mut shown = serde_json::Map::new();
    let overall = units.overall(sizes);
    for (cell, text) in [
        ("customer", given("--customer")),
        ("work_order", given("--work-order")),
        ("date", given("--date")),
        ("units", Some(units.label())),
        ("overall", Some(overall.as_str())),
    ] {
        match text {
            Some(text) if cells.contains(&cell) => {
                shown.insert(cell.to_owned(), json!(text));
            }
            Some(_) => notes.push(format!("the title block has no `{cell}` cell: it was left out")),
            None => {}
        }
    }
    if !shown.is_empty() {
        exec("drawing.sheet.set", json!({"sheet": sheet_id, "title_block_overrides": shown}))?;
    }

    // The overall sizes: width and height on the front view, depth on the top view. A size with no
    // two flat faces to measure between (a round part's) is left to the title block's overall size.
    let views = sheet["views"].as_array().map(Vec::as_slice).unwrap_or_default();
    // The front view is the one the top view is projected from: the isometric view is a base view too.
    let top = views.iter().find(|view| view["kind"] == "projected" && view["side"] == "above");
    let front = top.and_then(|top| views.iter().find(|view| view["id"] == top["parent"]));
    let mut dimensions = Vec::new();
    for (view, direction) in [(front, "horizontal"), (front, "vertical"), (top, "vertical")] {
        let Some(view) = view else { continue };
        let kind = json!({"overall": {"body": body, "direction": direction}});
        let added = exec("drawing.dimension.add", json!({"view": view["id"], "decimals": 3, "kind": kind})).and_then(|added| {
            let read = exec("drawing.dimension.inspect", json!({"dimension": added["dimension"]}))?;
            let mm = read["value"].as_f64().ok_or("it gave no size")?;
            let text = units.dual(mm);
            exec("drawing.dimension.edit", json!({"dimension": added["dimension"], "set": {"override_text": text}}))?;
            Ok(text)
        });
        dimensions.push(match added {
            Ok(text) => json!({"view": view["label"], "direction": direction, "text": text}),
            Err(why) => json!({"view": view["label"], "direction": direction, "left_out": why}),
        });
    }

    let keywords = given("--keywords").unwrap_or("reference print");
    let written = exec("drawing.export", json!({"format": "pdf", "path": out, "stamp": false, "keywords": keywords}))?;
    Ok(json!({
        "pdf": out,
        "bytes": written["bytes"],
        "drawing": name,
        "body": body,
        "overall_mm": sizes,
        "dimensions": dimensions,
        "outside_sheet": written["outside_sheet"],
        "notes": notes,
    }))
}
