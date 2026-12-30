//! The shortest a toolpath's tool can stick out of its holder and still clear, as the background
//! check found it: the row in the toolpath's form, and what the Tools list says for a tool over every
//! toolpath that has it. Using it changes the tool, so it changes in all of them.

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_stick_out::CLEARANCE;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::is_manual_nc;
use solidcraft_engine::doc::manufacture::model::Tool;

use crate::SolveApp;
use crate::manufacture_operation_form::tool_label;
use crate::manufacture_window::tool_size;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// What the check says of one toolpath, lengths in mm.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StickOut {
    pub(crate) operation: String,
    /// `None` where it couldn't be told.
    pub(crate) shortest: Option<f64>,
    /// The holder or the spindle meets something as the tool sticks out now.
    pub(crate) too_short: bool,
}

/// The `stick_outs` of a `cam.simulate` answer.
pub(crate) fn read(answer: &Value) -> Vec<StickOut> {
    let one = |v: &Value| {
        Some(StickOut {
            operation: v["operation"].as_str()?.to_owned(),
            shortest: v["shortest"].as_f64().filter(|s| s.is_finite() && *s > 0.0),
            too_short: v["too_short"].as_bool().unwrap_or(false),
        })
    };
    answer["stick_outs"].as_array().into_iter().flatten().filter_map(one).collect()
}

/// What is known of a tool over the toolpaths that have it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OfTool {
    /// The longest of their shortest, and the toolpath that needs it.
    pub(crate) longest: Option<(f64, String)>,
    /// How many of them have no answer that still holds.
    pub(crate) unknown: usize,
    /// One of those is being worked out now.
    pub(crate) coming: bool,
    pub(crate) too_short: bool,
    /// How many toolpaths have the tool.
    pub(crate) used: usize,
}

impl OfTool {
    /// The shortest that clears all of them; `None` until every one of them is told.
    pub(crate) fn shortest(&self) -> Option<f64> {
        self.longest.as_ref().filter(|_| self.unknown == 0).map(|(mm, _)| *mm)
    }
}

/// What the Tools list says under Shortest: never nothing, so that a check still going on isn't taken
/// for a tool that has no answer.
pub(crate) fn shortest_words(doc: &Document, all: &OfTool) -> String {
    match all.shortest() {
        Some(mm) => tool_size(doc, mm).trim_end_matches(crate::length_input::unit(doc)).trim().to_owned(),
        None if all.coming => tr!("ui.cam_tools_shortest_checking").to_owned(),
        None => tr!("ui.cam_tools_shortest_unknown").to_owned(),
    }
}

/// What the checks that still hold say of the tool `id`.
pub(crate) fn of_tool(app: &SolveApp, id: &str) -> OfTool {
    let mut out = OfTool::default();
    let with = app.session.doc.manufacture.setups.iter().flat_map(|s| &s.operations);
    for op in with.filter(|o| o.tool == id && !o.suppressed && !is_manual_nc(o)) {
        out.used += 1;
        let found = crate::manufacture_actions::stick_out(app, &op.id);
        out.too_short |= found.is_some_and(|f| f.too_short);
        match found.and_then(|f| f.shortest) {
            Some(mm) if out.longest.as_ref().is_none_or(|(most, _)| mm > *most) => out.longest = Some((mm, op.name.clone())),
            Some(_) => {}
            None => {
                out.unknown += 1;
                out.coming |= found.is_none() && crate::manufacture_actions::stick_out_coming(app, &op.id);
            }
        }
    }
    out
}

/// `tool` sticking out `mm`, as `cam.tools.add` takes it in the old one's place.
pub(crate) fn sticking_out(tool: &Tool, mm: f64) -> Option<Value> {
    let mut v = serde_json::to_value(tool).ok()?;
    let o = v.as_object_mut()?;
    o.insert("body_length".into(), json!(mm));
    // An overall length shorter than that can't be right: 0, not known, as the tool's form has it.
    if tool.overall_length > 0.0 && tool.overall_length + 1e-9 < mm {
        o.insert("overall_length".into(), json!(0.0));
    }
    Some(json!({ "tools": [v] }))
}

/// What a press gives the tool, and whether it may.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Offer {
    /// The longest any toolpath with the tool is known to need.
    pub(crate) mm: f64,
    /// Not while it is shorter than the tool sticks out now and a toolpath with it isn't told: that
    /// one may need more.
    pub(crate) press: bool,
}

/// What the row offers `tool` in a toolpath that needs `mine`.
pub(crate) fn offer(tool: &Tool, mine: f64, all: &OfTool) -> Offer {
    let mm = all.longest.as_ref().map_or(mine, |(most, _)| most.max(mine));
    Offer { mm, press: all.unknown == 0 || mm >= tool.body_length - SAME }
}

/// Lengths nearer than this are the same, mm.
const SAME: f64 = 1e-6;

/// What pointing at the shortest says: what a press does or why there is none, and which toolpath
/// needs the most.
fn help(doc: &Document, tool: &Tool, mine: &StickOut, own: f64, all: &OfTool, offer: Offer) -> String {
    let count = all.unknown.to_string();
    let mut lines = Vec::new();
    if mine.too_short {
        lines.push(tr!("ui.cam_op_stick_out_too_short").to_string());
    }
    if offer.press {
        let clear = tool_size(doc, CLEARANCE);
        lines.push(tr!("ui.cam_op_stick_out_use", tool = &tool_label(doc, tool), clear = &clear).to_string());
    } else {
        lines.push(tr!("ui.cam_op_stick_out_wait", count = &count).to_string());
    }
    if let Some((most, by)) = all.longest.as_ref().filter(|(most, _)| *most > own + SAME) {
        lines.push(tr!("ui.cam_op_stick_out_other", own = &tool_size(doc, own), toolpath = by, value = &tool_size(doc, *most)).to_string());
    }
    if offer.press && all.unknown > 0 {
        lines.push(tr!("ui.cam_op_stick_out_unknown", count = &count).to_string());
    }
    lines.join("\n")
}

/// How wide the row's number and what it offers are beside each other.
fn room(ui: &egui::Ui, now: &str, words: Option<&str>) -> f32 {
    let wide = |text: &str, style: egui::TextStyle| {
        ui.painter().layout_no_wrap(text.to_owned(), style.resolve(ui.style()), egui::Color32::PLACEHOLDER).size().x.ceil()
    };
    let space = ui.spacing();
    let words = words.map_or(0.0, |words| space.item_spacing.x + wide(words, egui::TextStyle::Button) + 2.0 * space.button_padding.x);
    wide(now, egui::TextStyle::Body) + words + 1.0
}

/// The Stick-out row: what `tool` sticks out now and, while the check of the toolpath `operation` as
/// it is saved still holds, the shortest that clears every toolpath with the tool. The stick-out to
/// give the tool, once that is pressed.
pub(crate) fn row(app: &SolveApp, ui: &mut egui::Ui, tool: &Tool, operation: Option<&str>) -> Option<f64> {
    let doc = &app.session.doc;
    if !(tool.body_length.is_finite() && tool.body_length > 0.0) {
        return None;
    }
    let t = solidcraft_theme::Tokens::get();
    let found = operation.and_then(|id| crate::manufacture_actions::stick_out(app, id));
    // Both in one narrow box: the unit is the one of every box of the form.
    let shown = |mm: f64| tool_size(doc, mm).trim_end_matches(crate::length_input::unit(doc)).trim().to_owned();
    let now = shown(tool.body_length);
    let offered = found.and_then(|f| f.shortest.map(|mm| (f, mm))).map(|(found, own)| {
        let all = of_tool(app, &tool.id);
        let offer = offer(tool, own, &all);
        (offer, tr!("ui.cam_op_stick_out_shortest", value = &shown(offer.mm)).to_string(), help(doc, tool, found, own, &all, offer))
    });
    let mut press = None;
    // In a narrow panel they start nearer to the row's name: what doesn't fit is out of sight.
    let room = room(ui, &now, offered.as_ref().map(|(_, words, _)| words.as_str()));
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam_op_tip_stick_out"), |ui| {
        ui_kit::with_control_room(ui, room, |ui| {
            ui_kit::row(ui, tr!("ui.cam_tools_column_stick_out"), |ui| {
                ui.horizontal(|ui| {
                    let red = found.is_some_and(|f| f.too_short);
                    let now = ui.add(egui::Label::new(egui::RichText::new(now).color(if red { t.error } else { t.form_ink })).extend());
                    if red {
                        now.backing_on_hover_text(tr!("ui.cam_op_stick_out_too_short"));
                    }
                    let Some((offer, words, help)) = offered else { return };
                    if !offer.press {
                        ui.add(egui::Label::new(egui::RichText::new(words).color(t.form_dim)).extend()).backing_on_hover_text(help);
                        return;
                    }
                    let button = ui_kit::button(ui, words, ui_kit::Button::Small);
                    crate::scenario::publish_target("cam:stick-out-shortest", button.rect);
                    if button.backing_on_hover_text(help).clicked() {
                        press = Some(offer.mm);
                    }
                });
            });
        });
    });
    // Pressed as it is already, there is nothing to change.
    press.filter(|mm| (mm - tool.body_length).abs() > SAME)
}

#[cfg(test)]
#[path = "manufacture_stick_out_tests.rs"]
mod tests;
