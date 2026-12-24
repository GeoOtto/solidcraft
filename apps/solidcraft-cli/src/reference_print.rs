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

/// The switch that leaves the hole callouts off the print.
const NO_HOLES: &str = "--no-hole-sizes";
/// The text height of a hole callout, in mm on paper.
const CALLOUT_CAP_MM: f64 = 3.0;
/// From a view's boundary to its callouts' text, and from one callout's line to the next, in mm on paper.
const CALLOUT_GAP_MM: f64 = 10.0;
/// How far a view's ordinate sizes stand off its part, on paper, in mm: across below it, up on its
/// right (the overall sizes take its top and left).
const ORDINATE_OFFSET_MM: f64 = 8.0;
/// The paper the ordinate sizes take beside a view, offset and turned numbers, which its hole
/// callouts start past.
const ORDINATE_BAND_MM: f64 = 20.0;
const CALLOUT_LINE_MM: f64 = 6.0;
/// How nearly a hole's axis lies along a view's line of sight for the view to show it as a circle.
const ALONG: f64 = 1.0 - 1e-9;
/// The text height of a hole's tag on its view, and its gap from the hole's rim, in mm on paper.
const TAG_CAP_MM: f64 = 2.0;
const TAG_GAP_MM: f64 = 0.5;
/// The text height of the hole table and of a view's `X0 Y0` mark, in mm on paper.
const TABLE_CAP_MM: f64 = 2.5;
/// Between the table's columns, between its blocks of rows, and round it to anything else on the sheet, in mm.
const TABLE_COLUMN_GAP_MM: f64 = 5.0;
const TABLE_BLOCK_GAP_MM: f64 = 10.0;
const TABLE_CLEAR_MM: f64 = 4.0;
/// The most blocks of rows the table is split into, side by side, to fit.
const TABLE_MOST_BLOCKS: usize = 4;
/// From the paper's edge to the border, in mm.
const BORDER_MM: f64 = 10.0;
/// How far apart the places tried for the table are, in mm.
const TABLE_STEP_MM: f64 = 1.0;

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
    crate::known_args("reference-print", args, VALUED, &[NO_HOLES], true)?;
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

/// The largest body's name and every body's box together, as its lowest and highest corners in mm.
fn bodies(s: &mut Session) -> Result<(String, [[f64; 3]; 2]), String> {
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
        (Some((_, name)), Some((low, high))) => Ok((name, [low, high])),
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
    let (body, corners) = bodies(s)?;
    // To a millionth of a millimetre: a box's corners carry the last bits of the kernel's arithmetic.
    let sizes: [f64; 3] = std::array::from_fn(|i| ((corners[1][i] - corners[0][i]) * 1e6).round() / 1e6);
    let stem = std::path::Path::new(model).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let part = given("--part").unwrap_or(&stem);
    let name = match given("--rev") {
        Some(rev) => format!("{part} Rev {rev} Reference Print"),
        None => format!("{part} Reference Print"),
    };
    let mut exec = |cmd: &str, p: Value| s.execute(cmd, &p).map_err(|e| format!("reference-print: {cmd}: {e}"));
    let length_units = if units == Units::Inch { "in" } else { "mm" };
    let paper = json!({"size": {"standard": "ansi_b"}, "orientation": "landscape"});
    let created = exec("drawing.create", json!({"name": name, "units": length_units, "first_sheet_paper": paper.clone()}))?;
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
        exec("drawing.sheet.set", json!({"sheet": sheet_id, "title_block_overrides": shown.clone()}))?;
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
            // A round part's size across is its diameter (0.67 reads it off the cylinder): keep its sign.
            let sign = if read["text"].as_str().is_some_and(|t| t.starts_with('\u{d8}')) { "\u{d8}" } else { "" };
            let text = format!("{sign}{}", units.dual(mm));
            exec("drawing.dimension.edit", json!({"dimension": added["dimension"], "set": {"override_text": text}}))?;
            Ok(text)
        });
        dimensions.push(match added {
            Ok(text) => json!({"view": view["label"], "direction": direction, "text": text}),
            Err(why) => json!({"view": view["label"], "direction": direction, "left_out": why}),
        });
    }

    let right = views.iter().find(|view| view["kind"] == "projected" && view["side"] == "right");
    let holes = if args.iter().any(|arg| arg == NO_HOLES) {
        json!({"callouts": [], "not_shown": 0, "table": null})
    } else {
        let (mut holes, rows) = hole_callouts(&mut exec, [(top, Beside::Right), (front, Beside::Below), (right, Beside::Right)], corners, units)?;
        holes["table"] = if rows.is_empty() {
            Value::Null
        } else {
            let keep_out = title_block_rect(block);
            match hole_table(&mut exec, &sheet_id, &rows, Some(keep_out), units)? {
                Some(table) => table,
                // No room beside the views: the table gets a sheet of its own, with the same title block.
                None => {
                    let added = exec("drawing.sheet.add", json!({"name": "Hole locations", "size": paper["size"], "orientation": "landscape"}))?;
                    let second = added["sheet"].clone();
                    exec("drawing.sheet.set", json!({"sheet": second, "title_block": block}))?;
                    if !shown.is_empty() {
                        exec("drawing.sheet.set", json!({"sheet": second, "title_block_overrides": shown}))?;
                    }
                    if let Some(logo) = given("--logo").filter(|_| cells.contains(&"logo")) {
                        exec("drawing.title_block.logo", json!({"cell": "logo", "file": logo, "sheets": [second]}))?;
                    }
                    match hole_table(&mut exec, &second, &rows, Some(keep_out), units)? {
                        Some(table) => table,
                        None => json!({"sheet": second, "rows": [], "not_listed": rows.len()}),
                    }
                }
            }
        };
        holes
    };

    let keywords = given("--keywords").unwrap_or("reference print");
    let written = exec("drawing.export", json!({"format": "pdf", "path": out, "stamp": false, "keywords": keywords}))?;
    Ok(json!({
        "pdf": out,
        "bytes": written["bytes"],
        "drawing": name,
        "body": body,
        "overall_mm": sizes,
        "dimensions": dimensions,
        "holes": holes,
        "outside_sheet": written["outside_sheet"],
        "notes": notes,
    }))
}

/// Where a view's callouts stand: in a column to its right, or in rows under it.
#[derive(Clone, Copy)]
enum Beside {
    Right,
    Below,
}

/// Three numbers of a reply, as a vector.
fn vector(v: &Value) -> Option<[f64; 3]> {
    let v = v.as_array()?;
    Some([v.first()?.as_f64()?, v.get(1)?.as_f64()?, v.get(2)?.as_f64()?])
}

/// Two numbers of a reply.
fn pair(v: &Value) -> Option<[f64; 2]> {
    let v = v.as_array()?;
    Some([v.first()?.as_f64()?, v.get(1)?.as_f64()?])
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A view as a callout needs it: its id and label, its line of sight and paper axes in the model,
/// half its boundary's size on paper, and, for the hole table, the lower-left corner of the parts'
/// box as it sees it (`datum`, along its axes in model mm), the middle of what it shows (`middle`,
/// the same way) and its scale.
struct Seen<'a> {
    view: &'a Value,
    sight: [f64; 3],
    x: [f64; 3],
    y: [f64; 3],
    half: [f64; 2],
    beside: Beside,
    datum: [f64; 2],
    middle: [f64; 2],
    scale: f64,
}

/// One row of the hole table: a hole's tag and where its centre is from its view's `X0 Y0`, in mm.
struct Row {
    tag: String,
    x: f64,
    y: f64,
}

/// A view's scale as its settings write it, `2:1` or `1:5`, as a number.
fn scale_of(text: &str) -> Option<f64> {
    let (paper, model) = text.split_once(':')?;
    let (paper, model): (f64, f64) = (paper.trim().parse().ok()?, model.trim().parse().ok()?);
    (paper > 0.0 && model > 0.0).then(|| paper / model)
}

/// The letter of the `n`th kind of hole from 0: A to Z, then AA, AB and on.
fn letter(n: usize) -> String {
    let mut n = n + 1;
    let mut text = Vec::new();
    while n > 0 {
        n -= 1;
        text.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    text.iter().rev().collect()
}

/// A hole's callout: its diameter and depth in both units, then its counterbore or countersink on
/// a line of its own, with the count of holes alike in front when there are several.
fn callout_text(hole: &Value, count: usize, units: Units) -> Option<String> {
    let size = |v: &Value| v.as_f64().map(|mm| units.dual(mm));
    let mut text = if count > 1 { format!("{count}X ") } else { String::new() };
    text.push_str(&format!("\u{d8}{}", size(&hole["diameter"])?));
    if hole["through"] == true {
        text.push_str(" THRU");
    } else {
        text.push_str(&format!(" x {} DEEP", size(&hole["depth"])?));
    }
    if let (Some(diameter), Some(depth)) = (size(&hole["counterbore"]["diameter"]), size(&hole["counterbore"]["depth"])) {
        text.push_str(&format!("\nCBORE \u{d8}{diameter} x {depth} DEEP"));
    }
    if let (Some(diameter), Some(angle)) = (size(&hole["countersink"]["diameter"]), hole["countersink"]["angle_deg"].as_f64()) {
        text.push_str(&format!("\nCSK \u{d8}{diameter} x {angle:.0}\u{b0}"));
    }
    Some(text)
}

/// One callout for each kind of hole a view sees end-on, on the hole nearest the view's upper right,
/// lettered A, B and on: `{callouts: [{view, tag, text, count} | {.., no_leader}], not_shown}` (`no_leader`: why no rim
/// took a leader, the callout then standing beside the view on its own), and
/// a row for each hole called out, tagged A1, A2 and on from the top left, measured from the lower-left
/// corner of the parts' box as its view sees it (`corners`); each such view gets the holes' centre
/// marks and ordinate sizes from that corner (`views`, see [`hole_ordinates`]). The holes
/// are read from the bodies' exact faces (`inspect.holes`), whatever made them, and grouped as it groups
/// them; a hole no view looks along is counted in `not_shown` and gets none.
fn hole_callouts(
    exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>,
    views: [(Option<&Value>, Beside); 3],
    corners: [[f64; 3]; 2],
    units: Units,
) -> Result<(Value, Vec<Row>), String> {
    let found = exec("inspect.holes", json!({}))?;
    let holes = found["holes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let box_corners: Vec<[f64; 3]> = (0..8).map(|k: usize| std::array::from_fn(|i| corners[usize::from(k & (1 << i) != 0)][i])).collect();
    let lowest = |axis: [f64; 3]| box_corners.iter().map(|c| dot(*c, axis)).fold(f64::INFINITY, f64::min);
    let mut seen = Vec::new();
    for (view, beside) in views {
        let Some(view) = view else { continue };
        let read = exec("drawing.view.inspect", json!({"view": view["id"]}))?;
        let (Some(sight), Some(x), Some(y)) =
            (vector(&read["direction"]["direction"]), vector(&read["direction"]["x"]), vector(&read["direction"]["y"]))
        else {
            continue;
        };
        let (Some(low), Some(high)) = (pair(&read["boundary_mm"]["min"]), pair(&read["boundary_mm"]["max"])) else { continue };
        let middle = match (pair(&read["extents"]["min"]), pair(&read["extents"]["max"])) {
            (Some(min), Some(max)) => [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
            _ => continue,
        };
        let scale = read["settings"]["scale"]["value"].as_str().and_then(scale_of).unwrap_or(1.0);
        let half = [(high[0] - low[0]) / 2.0, (high[1] - low[1]) / 2.0];
        seen.push(Seen { view, sight, x, y, half, beside, datum: [lowest(x), lowest(y)], middle, scale });
    }
    let mut callouts = Vec::new();
    let mut rows = Vec::new();
    let mut placed = vec![0.0_f64; seen.len()];
    let mut marked = vec![false; seen.len()];
    let mut on_view: Vec<Vec<&Value>> = vec![Vec::new(); seen.len()];
    let mut shown = 0;
    for group in found["groups"].as_array().into_iter().flatten() {
        let members: Vec<&Value> =
            group["holes"].as_array().into_iter().flatten().filter_map(|i| holes.get(usize::try_from(i.as_u64()?).ok()?)).collect();
        for (at, view) in seen.iter().enumerate() {
            // Each hole goes to the first view that shows it as a circle, so one seen from both
            // ends is called out once.
            let here: Vec<&Value> = members
                .iter()
                .copied()
                .filter(|hole| facing_view(hole, view) && !seen[..at].iter().any(|earlier| facing_view(hole, earlier)))
                .collect();
            if here.is_empty() {
                continue;
            }
            let across = |hole: &&Value| vector(&hole["center"]).map_or(f64::MIN, |c| dot(c, view.x) + dot(c, view.y));
            let Some(hole) = here.iter().copied().max_by(|a, b| across(a).total_cmp(&across(b))) else { continue };
            let Some(text) = callout_text(hole, here.len(), units) else { continue };
            let tag = letter(callouts.len());
            shown += here.len();
            let lines = text.lines().count() as f64;
            let paper = match view.beside {
                Beside::Right => [view.half[0] + ORDINATE_BAND_MM + CALLOUT_GAP_MM, view.half[1] - placed[at]],
                Beside::Below => [-view.half[0], -view.half[1] - ORDINATE_BAND_MM - CALLOUT_GAP_MM - placed[at]],
            };
            placed[at] += CALLOUT_LINE_MM * lines;
            let mut entry = json!({"view": view.view["label"], "tag": tag, "text": text, "count": here.len()});
            let content = format!("{tag}: {text}");
            // On the first point that is an edge; with none, beside the view with no leader, the
            // letters on the holes saying which they are.
            let mut added = Err("the hole gave no rim to point at".to_owned());
            for point in rims(hole, view) {
                let anchor = json!({"edge": {"view": view.view["id"], "edge": point}});
                added = exec(
                    "drawing.note.add",
                    json!({"anchor": anchor, "at": paper, "at_edge": "picked", "content": content, "cap_mm": CALLOUT_CAP_MM}),
                );
                if added.is_ok() {
                    break;
                }
            }
            if let Err(why) = added {
                exec("drawing.note.add", json!({"anchor": {"view": view.view["id"]}, "at": paper, "content": content, "cap_mm": CALLOUT_CAP_MM}))?;
                entry["no_leader"] = json!(why);
            }
            callouts.push(entry);

            // The rows, from the top left: highest first, then left to right, each tag written
            // just above and right of its hole.
            let mut places: Vec<([f64; 2], [f64; 3], f64)> = here
                .iter()
                .filter_map(|hole| Some((vector(&hole["center"])?, hole["diameter"].as_f64().unwrap_or(0.0))))
                .map(|(c, d)| ([dot(c, view.x) - view.datum[0], dot(c, view.y) - view.datum[1]], c, d))
                .collect();
            places.sort_by(|(a, ..), (b, ..)| (b[1] * 1e6).round().total_cmp(&(a[1] * 1e6).round()).then(a[0].total_cmp(&b[0])));
            for (n, ([x, y], centre, diameter)) in places.into_iter().enumerate() {
                let name = format!("{tag}{}", n + 1);
                let paper = on_paper(centre, view);
                let off = diameter / 2.0 * view.scale * std::f64::consts::FRAC_1_SQRT_2 + TAG_GAP_MM;
                exec(
                    "drawing.note.add",
                    json!({"anchor": {"view": view.view["id"]}, "at": [paper[0] + off, paper[1] + off], "content": name, "cap_mm": TAG_CAP_MM}),
                )?;
                rows.push(Row { tag: name, x, y });
            }
            marked[at] = true;
            on_view[at].extend(here.iter().copied());
        }
    }
    // Each view with holes: the holes' centre marks, and ordinate sizes from the parts' corner to
    // each hole across and up, the corner reading 0; where the corner is no corner of the part
    // (a rounded or cut-off one), a cross marks it instead, named `X0 Y0`.
    let mut ordinates = Vec::new();
    for (at, view) in seen.iter().enumerate() {
        if !marked[at] {
            continue;
        }
        let mut entry = json!({"view": view.view["label"]});
        if let Err(why) = exec("drawing.auto_center_mark.set", json!({"view": view.view["id"], "enabled": true})) {
            entry["centre_marks_left_out"] = json!(why);
        }
        match hole_ordinates(exec, view, corners, &on_view[at], units) {
            Ok(made) => entry["ordinates"] = json!(made),
            Err(why) => {
                entry["ordinates_left_out"] = json!(why);
                // A cross on the corner, and its name just below and left of it, beside the part.
                let corner = [(view.datum[0] - view.middle[0]) * view.scale, (view.datum[1] - view.middle[1]) * view.scale];
                let cross = json!({"anchor": {"view": view.view["id"]}, "at": corner, "align": "centre", "content": "+", "cap_mm": TABLE_CAP_MM});
                exec("drawing.note.add", cross)?;
                let mark = json!({"anchor": {"view": view.view["id"]}, "at": [corner[0] - 1.0, corner[1] - 2.0 * TABLE_CAP_MM],
                    "align": "right", "content": "X0 Y0", "cap_mm": TABLE_CAP_MM});
                exec("drawing.note.add", mark)?;
            }
        }
        ordinates.push(entry);
    }
    Ok((json!({"callouts": callouts, "not_shown": holes.len().saturating_sub(shown), "views": ordinates}), rows))
}

/// The most holes one set of ordinate sizes takes (the drawing's own limit).
const MOST_ORDINATES: usize = 64;
/// Two holes closer than this along a direction, in model mm, share one ordinate size.
const SAME_PLACE_MM: f64 = 1e-4;

/// Ordinate sizes on `view` from the parts' box corner its hole table measures from (`datum`),
/// which must be a corner of the part, to the centre of each hole: one set across, one up, in the
/// print's leading unit, holes in line sharing one. `[{direction, count}]`, or why there are none.
fn hole_ordinates(
    exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>,
    view: &Seen<'_>,
    corners: [[f64; 3]; 2],
    holes: &[&Value],
    units: Units,
) -> Result<Vec<Value>, String> {
    if holes.len() > MOST_ORDINATES {
        return Err(format!("{} holes, more than one set of ordinates takes ({MOST_ORDINATES}): the hole table has them", holes.len()));
    }
    let id = &view.view["id"];
    // The box's corners at the datum: the near one and the far one along the line of sight.
    let at_datum: Vec<[f64; 3]> = (0..8)
        .map(|k: usize| std::array::from_fn(|i| corners[usize::from(k & (1 << i) != 0)][i]))
        .filter(|c: &[f64; 3]| (dot(*c, view.x) - view.datum[0]).abs() < 1e-6 && (dot(*c, view.y) - view.datum[1]).abs() < 1e-6)
        .collect();
    let decimals = if units == Units::Inch { 3 } else { 2 };
    // Whether the drawing would take this set, adding nothing.
    let fits = |exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>, origin: [f64; 3], target: Value| {
        exec(
            "drawing.dimension.add",
            json!({"view": id, "decimals": decimals, "dry_run": true,
                "kind": {"ordinate": {"origin": origin, "targets": [target], "direction": "horizontal"}}}),
        )
        .is_ok()
    };
    // The corner: the first point at the datum that is a corner of the part.
    let first_rim = holes.first().map(|hole| rims(hole, view)).unwrap_or_default();
    let origin = at_datum
        .iter()
        .copied()
        .find(|origin| first_rim.iter().any(|p| fits(exec, *origin, json!({"centre": p}))))
        .ok_or("the parts' corner the hole table measures from is no corner of the part")?;
    // Each hole's centre, picked by the first of its rim points that is an edge, and where it sits
    // across and up the view.
    let mut picks: Vec<(Value, [f64; 2])> = Vec::new();
    for hole in holes {
        let pick = rims(hole, view)
            .into_iter()
            .map(|p| json!({"centre": p}))
            .find(|t| fits(exec, origin, t.clone()))
            .ok_or("a hole gave no rim to measure its centre from")?;
        let centre = vector(&hole["center"]).ok_or("a hole gave no centre")?;
        picks.push((pick, [dot(centre, view.x), dot(centre, view.y)]));
    }
    let mut made = Vec::new();
    for (axis, direction, offset) in [(0, "horizontal", -ORDINATE_OFFSET_MM), (1, "vertical", -ORDINATE_OFFSET_MM)] {
        // Holes in line give one size: the first of each place along this direction.
        let mut seen_at: Vec<f64> = Vec::new();
        let mut targets = Vec::new();
        for (pick, at) in &picks {
            if seen_at.iter().all(|s| (s - at[axis]).abs() > SAME_PLACE_MM) {
                seen_at.push(at[axis]);
                targets.push(pick.clone());
            }
        }
        exec(
            "drawing.dimension.add",
            json!({"view": id, "decimals": decimals, "offset_mm": offset,
                "kind": {"ordinate": {"origin": origin, "targets": targets, "direction": direction}}}),
        )
        .and_then(|added| if added["status"] == "ok" { Ok(added) } else { Err(format!("it read {}", added["status"])) })?;
        made.push(json!({"direction": direction, "count": targets.len()}));
    }
    Ok(made)
}

/// The paper the default title block takes, `[min x, min y, max x, max y]` in mm: on the border, in
/// its lower-right corner.
fn title_block_rect(block: &Value) -> [f64; 4] {
    let size = pair(&block["size_mm"]).unwrap_or([180.0, 55.0]);
    let right = SHEET_MM[1] - BORDER_MM;
    [right - size[0], BORDER_MM, right, BORDER_MM + size[1]]
}

/// Whether two boxes `[min x, min y, max x, max y]` overlap.
fn overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// The hole table, put on `sheet` where it clears everything already drawn there and `keep_out`:
/// a column each for the tags and the two distances in both units, split into side-by-side blocks
/// when that is what fits, under a heading. `{sheet, rows, blocks}`, or none when it fits nowhere
/// (whatever it added is taken away again).
fn hole_table(
    exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>,
    sheet: &Value,
    rows: &[Row],
    keep_out: Option<[f64; 4]>,
    units: Units,
) -> Result<Option<Value>, String> {
    let scene = exec("drawing.scene", json!({"sheet": sheet}))?;
    let mut taken: Vec<[f64; 4]> = scene["objects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|object| !object["kind"].as_str().is_some_and(|kind| kind.ends_with("border")))
        .filter_map(|object| {
            let (min, max) = (pair(&object["bounds_mm"]["min"])?, pair(&object["bounds_mm"]["max"])?);
            Some([min[0], min[1], max[0], max[1]])
        })
        .collect();
    taken.extend(keep_out);
    let room =
        [BORDER_MM + TABLE_CLEAR_MM, BORDER_MM + TABLE_CLEAR_MM, SHEET_MM[1] - BORDER_MM - TABLE_CLEAR_MM, SHEET_MM[0] - BORDER_MM - TABLE_CLEAR_MM];
    let column = |head: &str, cells: &mut dyn Iterator<Item = String>| -> String {
        std::iter::once(head.to_owned()).chain(cells).collect::<Vec<_>>().join("\n")
    };
    for blocks in 1..=TABLE_MOST_BLOCKS.min(rows.len()) {
        let per = rows.len().div_ceil(blocks);
        // Each note is written where the table would start at the paper's origin, then measured
        // and moved together to the first place with room for all of them.
        let mut notes: Vec<(Value, [f64; 2])> = Vec::new();
        let mut bounds = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        // A note added, and the box its text takes.
        let mut add = |exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>, at: [f64; 2], content: String| -> Result<[f64; 4], String> {
            let added = exec("drawing.note.add", json!({"anchor": {"sheet": sheet}, "at": at, "content": content, "cap_mm": TABLE_CAP_MM}))?;
            notes.push((added["note"].clone(), at));
            let corners: Vec<[f64; 2]> = added["layout"]["text_box"].as_array().into_iter().flatten().filter_map(pair).collect();
            Ok(corners.iter().fold([at[0], at[1], at[0], at[1]], |b, c| [b[0].min(c[0]), b[1].min(c[1]), b[2].max(c[0]), b[3].max(c[1])]))
        };
        let grow = |b: [f64; 4], c: [f64; 4]| [b[0].min(c[0]), b[1].min(c[1]), b[2].max(c[2]), b[3].max(c[3])];
        let mut x = 0.0;
        for chunk in rows.chunks(per) {
            for cells in [
                column("HOLE", &mut chunk.iter().map(|row| row.tag.clone())),
                column("X", &mut chunk.iter().map(|row| units.dual(row.x))),
                column("Y", &mut chunk.iter().map(|row| units.dual(row.y))),
            ] {
                let text = add(exec, [x, 0.0], cells)?;
                bounds = grow(bounds, text);
                x = text[2] + TABLE_COLUMN_GAP_MM;
            }
            x += TABLE_BLOCK_GAP_MM - TABLE_COLUMN_GAP_MM;
        }
        let heading = "HOLE LOCATIONS: X AND Y FROM EACH VIEW'S LOWER-LEFT CORNER (ITS 0 ORDINATES OR + X0 Y0 MARK)";
        let text = add(exec, [0.0, bounds[3] + 2.0 * TABLE_CAP_MM], heading.to_owned())?;
        bounds = grow(bounds, text);
        let size = [bounds[2] - bounds[0], bounds[3] - bounds[1]];
        // From the lower right of the room up and to the left: just above the title block first.
        let mut place = None;
        let mut low = room[1];
        'search: while low + size[1] <= room[3] {
            let mut left = room[2] - size[0];
            while left >= room[0] {
                let rect = [left, low, left + size[0], low + size[1]];
                let grown = [rect[0] - TABLE_CLEAR_MM, rect[1] - TABLE_CLEAR_MM, rect[2] + TABLE_CLEAR_MM, rect[3] + TABLE_CLEAR_MM];
                if !taken.iter().any(|other| overlap(grown, *other)) {
                    place = Some([left - bounds[0], low - bounds[1]]);
                    break 'search;
                }
                left -= TABLE_STEP_MM;
            }
            low += TABLE_STEP_MM;
        }
        match place {
            Some(shift) => {
                for (note, at) in &notes {
                    exec("drawing.note.edit", json!({"note": note, "set": {"at": [at[0] + shift[0], at[1] + shift[1]]}}))?;
                }
                let listed: Vec<Value> = rows.iter().map(|row| json!({"tag": row.tag, "x_mm": row.x, "y_mm": row.y})).collect();
                return Ok(Some(json!({"sheet": sheet, "rows": listed, "blocks": blocks})));
            }
            None => {
                for (note, _) in &notes {
                    exec("drawing.note.delete", json!({"note": note}))?;
                }
            }
        }
    }
    Ok(None)
}

/// Whether `view` shows `hole` as a circle: it looks along its axis, into its mouth or, for a
/// through hole, out of its far end.
fn facing_view(hole: &Value, view: &Seen<'_>) -> bool {
    vector(&hole["axis"]).is_some_and(|axis| {
        let along = dot(axis, view.sight);
        along > ALONG || (hole["through"] == true && along < -ALONG)
    })
}

/// Points that may lie inside one edge of a rim of `hole` the view sees, the likeliest first: the
/// end it looks into (or out of), at its counterbore's or countersink's diameter and then its own,
/// then the other end, each at 50 degrees round from the view's horizontal and then at three more
/// angles (a whole circle is two half edges that meet on that horizontal). A hole's ends are not
/// always plain circles on one face (one that breaks into a pocket floor, a chamfered mouth the hole
/// finder doesn't name), so the callout tries each until one is an edge.
fn rims(hole: &Value, view: &Seen<'_>) -> Vec<[f64; 3]> {
    let (Some(centre), Some(axis), Some(diameter)) = (vector(&hole["center"]), vector(&hole["axis"]), hole["diameter"].as_f64()) else {
        return Vec::new();
    };
    let depth = hole["depth"].as_f64().unwrap_or(0.0);
    let mouth = [&hole["counterbore"]["diameter"], &hole["countersink"]["diameter"]].into_iter().find_map(Value::as_f64);
    let near = if dot(axis, view.sight) > 0.0 { 0.0 } else { depth };
    let ends = [near, depth - near];
    let mut points = Vec::new();
    // 50, 130, 230 and 310 degrees round: the cosine and sine of 50 degrees, signed for each.
    const COS_50: f64 = 0.642_787_609_686_539_3;
    const SIN_50: f64 = 0.766_044_443_118_978;
    for (cos, sin) in [(COS_50, SIN_50), (-COS_50, SIN_50), (-COS_50, -SIN_50), (COS_50, -SIN_50)] {
        for (end, along) in ends.iter().enumerate() {
            let sizes = if end == 0 && near == 0.0 { [mouth, Some(diameter)] } else { [Some(diameter), None] };
            for size in sizes.into_iter().flatten() {
                points.push(std::array::from_fn(|i| centre[i] + axis[i] * along + size / 2.0 * (cos * view.x[i] + sin * view.y[i])));
            }
        }
    }
    points
}

/// Where a model point is on paper, from its view's centre, in mm.
fn on_paper(point: [f64; 3], view: &Seen<'_>) -> [f64; 2] {
    [(dot(point, view.x) - view.middle[0]) * view.scale, (dot(point, view.y) - view.middle[1]) * view.scale]
}
