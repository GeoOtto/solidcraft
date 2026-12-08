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
const CALLOUT_LINE_MM: f64 = 6.0;
/// How nearly a hole's axis lies along a view's line of sight for the view to show it as a circle.
const ALONG: f64 = 1.0 - 1e-9;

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

    let right = views.iter().find(|view| view["kind"] == "projected" && view["side"] == "right");
    let holes = if args.iter().any(|arg| arg == NO_HOLES) {
        json!({"callouts": [], "not_shown": 0})
    } else {
        hole_callouts(&mut exec, [(top, Beside::Right), (front, Beside::Below), (right, Beside::Right)], units)?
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

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A view as a callout needs it: its id and label, its line of sight and paper axes in the model,
/// and half its boundary's size on paper.
struct Seen<'a> {
    view: &'a Value,
    sight: [f64; 3],
    x: [f64; 3],
    y: [f64; 3],
    half: [f64; 2],
    beside: Beside,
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

/// One callout for each kind of hole a view sees end-on, on the hole nearest the view's upper right:
/// `{callouts: [{view, text, count} | {view, text, count, left_out}], not_shown}`. The holes are
/// read from the bodies' exact faces (`inspect.holes`), whatever made them, and grouped as it groups
/// them; a hole no view looks along is counted in `not_shown` and gets none.
fn hole_callouts(
    exec: &mut dyn FnMut(&str, Value) -> Result<Value, String>,
    views: [(Option<&Value>, Beside); 3],
    units: Units,
) -> Result<Value, String> {
    let found = exec("inspect.holes", json!({}))?;
    let holes = found["holes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut seen = Vec::new();
    for (view, beside) in views {
        let Some(view) = view else { continue };
        let read = exec("drawing.view.inspect", json!({"view": view["id"]}))?;
        let (Some(sight), Some(x), Some(y)) =
            (vector(&read["direction"]["direction"]), vector(&read["direction"]["x"]), vector(&read["direction"]["y"]))
        else {
            continue;
        };
        let side = |i: usize| Some((read["boundary_mm"]["max"][i].as_f64()? - read["boundary_mm"]["min"][i].as_f64()?) / 2.0);
        let (Some(width), Some(height)) = (side(0), side(1)) else { continue };
        seen.push(Seen { view, sight, x, y, half: [width, height], beside });
    }
    let mut callouts = Vec::new();
    let mut placed = vec![0.0_f64; seen.len()];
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
            shown += here.len();
            let lines = text.lines().count() as f64;
            let paper = match view.beside {
                Beside::Right => [view.half[0] + CALLOUT_GAP_MM, view.half[1] - placed[at]],
                Beside::Below => [-view.half[0], -view.half[1] - CALLOUT_GAP_MM - placed[at]],
            };
            placed[at] += CALLOUT_LINE_MM * lines;
            let mut entry = json!({"view": view.view["label"], "text": text, "count": here.len()});
            let added = rim(hole, view).ok_or_else(|| "the hole gave no rim to point at".to_owned()).and_then(|point| {
                let anchor = json!({"edge": {"view": view.view["id"], "edge": point}});
                exec("drawing.note.add", json!({"anchor": anchor, "at": paper, "at_edge": "picked", "content": text, "cap_mm": CALLOUT_CAP_MM}))
            });
            if let Err(why) = added {
                entry["left_out"] = json!(why);
            }
            callouts.push(entry);
        }
    }
    Ok(json!({"callouts": callouts, "not_shown": holes.len().saturating_sub(shown)}))
}

/// Whether `view` shows `hole` as a circle: it looks along its axis, into its mouth or, for a
/// through hole, out of its far end.
fn facing_view(hole: &Value, view: &Seen<'_>) -> bool {
    vector(&hole["axis"]).is_some_and(|axis| {
        let along = dot(axis, view.sight);
        along > ALONG || (hole["through"] == true && along < -ALONG)
    })
}

/// A point inside one edge of the rim `view` sees of `hole`: on its mouth, or on a through hole's
/// far end when the view looks out of it, 50 degrees round from the view's horizontal (a whole
/// circle is two half edges that meet on that horizontal).
fn rim(hole: &Value, view: &Seen<'_>) -> Option<[f64; 3]> {
    let (centre, axis) = (vector(&hole["center"])?, vector(&hole["axis"])?);
    let into = dot(axis, view.sight) > 0.0;
    // The mouth's edge is its counterbore's or countersink's when it has one.
    let mouth = [&hole["counterbore"]["diameter"], &hole["countersink"]["diameter"]].into_iter().find_map(Value::as_f64);
    let diameter = if into { mouth.or(hole["diameter"].as_f64())? } else { hole["diameter"].as_f64()? };
    let depth = if into { 0.0 } else { hole["depth"].as_f64()? };
    let (cos, sin) = (50.0_f64.to_radians().cos(), 50.0_f64.to_radians().sin());
    Some(std::array::from_fn(|i| centre[i] + axis[i] * depth + diameter / 2.0 * (cos * view.x[i] + sin * view.y[i])))
}
