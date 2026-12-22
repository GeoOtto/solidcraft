//! The shop's speeds and feeds on the operation and tool forms (George, 2026-12-22): what the
//! shop's own table gives for a tool, material and operation type, as `cam.feeds.shop` answers.
//! A new operation starts at those values; each box says where its value came from, and one the
//! person typed over has a button to go back. Shown in the design's unit.

use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::model::{Tool, ToolKind};

use crate::{SolveApp, length_input, ui_kit};

/// The boxes the table can fill, in the order [`ShopFeeds::values`] keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShopField {
    Rpm,
    CuttingFeed,
    PlungeFeed,
    Stepdown,
    /// The stepover, or an adaptive operation's optimal load.
    Stepover,
}

impl ShopField {
    pub(crate) const ALL: [ShopField; 5] = [ShopField::Rpm, ShopField::CuttingFeed, ShopField::PlungeFeed, ShopField::Stepdown, ShopField::Stepover];

    fn key(self) -> &'static str {
        match self {
            ShopField::Rpm => "spindle_rpm",
            ShopField::CuttingFeed => "cutting_feed",
            ShopField::PlungeFeed => "plunge_feed",
            ShopField::Stepdown => "stepdown",
            ShopField::Stepover => "stepover",
        }
    }
}

/// Where a value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// The table has this tool size in this material.
    ShopTable,
    /// The table's nearest size, scaled to this tool.
    NearestSize,
    /// The table has nothing for it: the app's own starting value.
    BuiltIn,
}

/// The table row behind a value; what the answer leaves out is not shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Why {
    kind: Option<ToolKind>,
    /// The row's tool diameter, mm.
    diameter: Option<f64>,
    material: Option<String>,
    /// How many of the shop's parts the row came from.
    parts: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShopValue {
    /// Rev/min, mm/min or mm.
    pub value: f64,
    pub from: Source,
    pub why: Why,
}

/// One answer of `cam.feeds.shop`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ShopFeeds {
    pub material: Option<String>,
    /// m/min.
    pub surface_speed: Option<f64>,
    /// mm.
    pub feed_per_tooth: Option<f64>,
    values: [Option<ShopValue>; 5],
}

fn positive(v: &Value) -> Option<f64> {
    v.as_f64().filter(|v| v.is_finite() && *v > 0.0)
}

fn words(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl ShopFeeds {
    /// The command's answer. A value that is missing, not a positive number, or from a source
    /// this build doesn't know is left out rather than shown as the shop's.
    pub(crate) fn read(answer: &Value) -> ShopFeeds {
        let value = |field: ShopField| {
            let v = &answer["values"][field.key()];
            let from = match v["from"].as_str()? {
                "shop_table" => Source::ShopTable,
                "nearest_size" => Source::NearestSize,
                "built_in" => Source::BuiltIn,
                _ => return None,
            };
            let why = &v["why"];
            let why = Why {
                kind: serde_json::from_value(why["tool_kind"].clone()).ok(),
                diameter: positive(&why["diameter"]),
                material: words(&why["material"]),
                parts: why["parts"].as_u64().filter(|n| *n > 0),
            };
            Some(ShopValue { value: positive(&v["value"])?, from, why })
        };
        ShopFeeds {
            material: words(&answer["material"]),
            surface_speed: positive(&answer["surface_speed"]),
            feed_per_tooth: positive(&answer["feed_per_tooth"]),
            values: ShopField::ALL.map(value),
        }
    }

    pub(crate) fn value(&self, field: ShopField) -> Option<&ShopValue> {
        ShopField::ALL.iter().position(|f| *f == field).and_then(|i| self.values.get(i)).and_then(Option::as_ref)
    }
}

/// What an answer was asked for: asked again only when one of these changes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Asked {
    setup: String,
    material: Option<String>,
    strategy: Option<&'static str>,
    tool: Tool,
}

/// The last answer and what it was asked for.
pub(crate) type Held = Option<(Asked, Option<ShopFeeds>)>;

/// `tool` without what the table doesn't look at, so typing a name, number or feed in the tool
/// form asks nothing.
fn sized(tool: &Tool) -> Tool {
    Tool { number: 0, length_offset: 0, diameter_offset: 0, source: None, description: String::new(), presets: Vec::new(), ..tool.clone() }
}

/// Ask for `tool` in `setup`, once each time something the answer depends on changes (the table
/// is on the shared drive). Returns whether it asked. A build without the command answers nothing.
pub(crate) fn read_once(app: &mut SolveApp, held: &mut Held, setup: &str, strategy: Option<&'static str>, tool: &Tool) -> bool {
    let material = app.session.doc.manufacture.setup(setup).and_then(|s| s.material.clone());
    let sized = sized(tool);
    let same = held.as_ref().is_some_and(|(a, _)| a.setup == setup && a.strategy == strategy && a.material == material && a.tool == sized);
    if same {
        return false;
    }
    let asked = Asked { setup: setup.to_owned(), material, strategy, tool: sized };
    let answer = app.session.execute("cam.feeds.shop", &json!({"setup": setup, "tool": tool, "strategy": strategy}));
    *held = Some((asked, answer.ok().map(|v| ShopFeeds::read(&v))));
    true
}

/// The hover: where the value came from, then the table row's tool, size, material and parts.
pub(crate) fn why_text(doc: &Document, v: &ShopValue) -> String {
    let source = match v.from {
        Source::ShopTable => tr!("ui.cam_shop_feeds_table"),
        Source::NearestSize => tr!("ui.cam_shop_feeds_nearest"),
        Source::BuiltIn => return tr!("ui.cam_shop_feeds_built_in").to_string(),
    };
    let mut lines = vec![source.to_string()];
    let size = v.why.diameter.map(|d| length_input::shown(doc, d));
    let tool = [v.why.kind.map(|k| crate::manufacture_tools::kind_label(k).to_string()), size];
    let row: Vec<String> = tool.into_iter().chain([v.why.material.clone()]).flatten().collect();
    if !row.is_empty() {
        lines.push(row.join(" · "));
    }
    if let Some(n) = v.why.parts {
        lines.push(tr!("ui.cam_shop_feeds_parts", count = &n.to_string()).to_string());
    }
    lines.join("\n")
}

/// A row for a box the table can fill: marked while the box holds the table's value (`shown`),
/// with a button to put it back once it doesn't. Returns whether Enter was accepted in the box
/// and whether the button was pressed (the caller puts the value back).
pub(crate) fn row(
    doc: &Document,
    ui: &mut egui::Ui,
    label: &str,
    text: &mut String,
    hint: &str,
    shop: Option<(&ShopValue, &str, bool)>,
) -> (bool, bool) {
    let Some((value, shown, holds)) = shop else { return ui_kit::marked_expr_row(ui, label, text, hint, None) };
    let why = why_text(doc, value);
    let built_in = value.from == Source::BuiltIn;
    let (icon, tip) = match (holds, built_in) {
        (true, false) => ("library", why),
        (true, true) => ("cam_tool", why),
        (false, false) => ("reset", format!("{}\n{why}", tr!("ui.cam_shop_feeds_use", value = shown))),
        (false, true) => ("reset", format!("{}\n{why}", tr!("ui.cam_shop_feeds_use_built_in", value = shown))),
    };
    ui_kit::marked_expr_row(ui, label, text, hint, Some(ui_kit::RowMark { icon, tip: &tip, button: !holds }))
}

/// The table's surface speed and chip load for the tool being edited, under its own feeds: SFM
/// with IPT, or IPR for hole tools (`per_rev`), in the design's unit. Nothing when the table has
/// neither.
pub(crate) fn tool_rows(ui: &mut egui::Ui, doc: &Document, feeds: &ShopFeeds, flutes: u32, per_rev: bool) {
    // Built-in numbers are not the shop's, so the tool form leaves them out.
    let Some(value) = [ShopField::Rpm, ShopField::CuttingFeed].iter().filter_map(|f| feeds.value(*f)).find(|v| v.from != Source::BuiltIn) else {
        return;
    };
    let inch = length_input::unit(doc) == "in";
    let (len, surf) = if inch { (25.4, 0.3048) } else { (1.0, 1.0) };
    let speed = feeds.surface_speed.map(|s| {
        let unit = if inch { tr!("ui.cam_feeds_sfm") } else { tr!("ui.cam_feeds_m_min") };
        (unit, trimmed(s / surf, 0))
    });
    let load = feeds.feed_per_tooth.and_then(|f| {
        let places = if inch { 5 } else { 4 };
        match (per_rev, inch) {
            (true, _) if flutes == 0 => None,
            (true, true) => Some((tr!("ui.cam_feeds_ipr"), trimmed(f * f64::from(flutes) / len, places))),
            (true, false) => Some((tr!("ui.cam_feeds_mm_rev"), trimmed(f * f64::from(flutes) / len, places))),
            (false, true) => Some((tr!("ui.cam_feeds_ipt"), trimmed(f / len, places))),
            (false, false) => Some((tr!("ui.cam_feeds_mm_tooth"), trimmed(f / len, places))),
        }
    });
    if speed.is_none() && load.is_none() {
        return;
    }
    let heading = match &feeds.material {
        Some(m) => tr!("ui.cam_shop_feeds_heading_material", material = m).to_string(),
        None => tr!("ui.cam_shop_feeds_heading").to_string(),
    };
    ui_kit::text(ui, &heading, ui_kit::Text::Note("cam_tool_shop_feeds"));
    let why = why_text(doc, value);
    ui_kit::with_row_label_tooltip(ui, &why, |ui| {
        for (label, text) in [speed, load].into_iter().flatten() {
            ui_kit::value_row(ui, label, &text);
        }
    });
}

fn trimmed(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

#[cfg(test)]
#[path = "manufacture_shop_feeds_tests.rs"]
mod tests;
