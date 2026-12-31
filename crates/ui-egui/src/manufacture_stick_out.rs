//! The shortest a toolpath's tool can stick out of its holder and still clear, as the background
//! check found it: the row in the toolpath's form, and what the Tools list says for a tool over every
//! toolpath that has it. Using it changes the tool, so it changes in all of them.

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_stick_out::CLEARANCE;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::is_manual_nc;
use solidcraft_engine::doc::manufacture::model::Tool;

use crate::SolveApp;
use crate::manufacture_operation_form::{OperationForm, tool_label};
use crate::manufacture_window::{Form, ManufactureWindow, tool_size};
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

/// The boxes of the tool's stick-out and flute length in a toolpath's form, and the tools changed in
/// them.
#[derive(Clone, Debug, Default)]
pub(crate) struct ToolSizes {
    /// The tool the boxes were filled from, with its stick-out and flute length, mm.
    filled: Option<(String, [f64; 2])>,
    boxes: [String; 2],
    /// A box was being typed in on the frame before.
    typing: bool,
    /// Why what was typed can't be used.
    wrong: Option<String>,
    /// Each tool changed here, as it was before and as it is now: canceling the form puts it back.
    changed: Vec<(Tool, Tool)>,
}

impl ToolSizes {
    /// Whether something is typed that the tool doesn't have yet: Enter gives it to the tool first,
    /// and the next one saves.
    pub(crate) fn typed(&self, doc: &Document) -> bool {
        self.filled.as_ref().is_some_and(|(_, was)| self.boxes != was.map(|mm| shown(doc, mm)))
    }
}

/// A length as the row shows it: the unit is the one of every box of the form.
fn shown(doc: &Document, mm: f64) -> String {
    tool_size(doc, mm).trim_end_matches(crate::length_input::unit(doc)).trim().to_owned()
}

/// `tool` with this stick-out and flute length, as `cam.tools.add` takes it in the old one's place.
fn resized(tool: &Tool, [out, flutes]: [f64; 2]) -> Option<Value> {
    let mut params = sticking_out(tool, out)?;
    let o = params["tools"][0].as_object_mut()?;
    o.insert("flute_length".into(), json!(flutes));
    // A tool without a neck has its shoulder at the end of its flutes.
    if (tool.shoulder_length - tool.flute_length).abs() <= SAME || tool.shoulder_length < flutes {
        o.insert("shoulder_length".into(), json!(flutes));
    }
    Some(params)
}

/// Gives the form's tool the sizes typed in its boxes, in every toolpath that has it.
pub(crate) fn give(app: &mut SolveApp, form: &mut OperationForm, sizes: [f64; 2]) -> Result<(), String> {
    let Some(was) = app.session.doc.manufacture.tool(&form.tool).cloned() else { return Ok(()) };
    let Some(params) = resized(&was, sizes) else { return Ok(()) };
    app.run("cam.tools.add", params)?;
    if let Some(now) = app.session.doc.manufacture.tool(&form.tool).cloned() {
        // The stepdown the tool gave goes by its new flutes.
        form.follow_tool(&app.session.doc, &was, &now);
        match form.tool_sizes.changed.iter_mut().find(|(first, _)| first.id == now.id) {
            Some((_, last)) => *last = now,
            None => form.tool_sizes.changed.push((was, now)),
        }
    }
    Ok(())
}

/// Puts back the tools a form changed that is gone and wasn't saved. A tool changed since by
/// something else stays as it is.
pub(crate) fn put_back(app: &mut SolveApp, w: &mut ManufactureWindow) {
    let forms = || w.form.iter().chain(w.open_forms.forms());
    let held: Vec<(Tool, Tool)> =
        forms().filter_map(|f| if let Form::Operation(f) = f { Some(f.tool_sizes.changed.clone()) } else { None }).flatten().collect();
    let gone: Vec<(Tool, Tool)> = w.resized.iter().filter(|(was, _)| held.iter().all(|(first, _)| first.id != was.id)).cloned().collect();
    w.resized = held;
    for (was, now) in gone {
        if app.session.doc.manufacture.tool(&now.id) == Some(&now)
            && let Ok(tool) = serde_json::to_value(&was)
            && let Err(e) = app.run("cam.tools.add", json!({ "tools": [tool] }))
        {
            w.error = Some(e);
        }
    }
}

/// How wide a row's control is that says `words` on a button.
fn room(ui: &egui::Ui, words: &str) -> f32 {
    let words = ui.painter().layout_no_wrap(words.to_owned(), egui::TextStyle::Button.resolve(ui.style()), egui::Color32::PLACEHOLDER);
    words.size().x.ceil() + 2.0 * ui.spacing().button_padding.x + 1.0
}

/// How far the form's tool sticks out and how long its flutes are, each in a box to change it, and
/// under them, while the check of the toolpath `operation` as it is saved still holds, the shortest
/// that clears every toolpath with the tool. The stick-out and flute length to give the tool.
pub(crate) fn rows(app: &SolveApp, ui: &mut egui::Ui, form: &mut OperationForm) -> Option<[f64; 2]> {
    let doc = &app.session.doc;
    let tool = doc.manufacture.tool(&form.tool)?;
    let operation = form.editing.as_deref().filter(|_| form.unchanged);
    let found = operation.and_then(|id| crate::manufacture_actions::stick_out(app, id));
    let now = [tool.body_length, tool.flute_length];
    let mut state = std::mem::take(&mut form.tool_sizes);
    if state.filled.as_ref().is_none_or(|(id, was)| *id != tool.id || *was != now) {
        state.filled = Some((tool.id.clone(), now));
        state.boxes = now.map(|mm| shown(doc, mm));
        state.wrong = None;
    }
    let tips = [tr!("ui.cam_op_tip_stick_out"), tr!("ui.cam_op_tip_flute_length")];
    let labels = [tr!("ui.cam_tools_column_stick_out"), tr!("ui.cam_op_flute_length")];
    let mut words = [tips.join("\n"), tr!("ui.cam_op_tip_tool_sizes").to_string()].join("\n");
    if found.is_some_and(|f| f.too_short) {
        words = format!("{}\n{words}", tr!("ui.cam_op_stick_out_too_short"));
    }
    let typing = crate::manufacture_page::typed_in(ui, |ui| {
        ui_kit::with_row_label_tooltip(ui, &words, |ui| {
            ui_kit::boxes_row(ui, tr!("ui.cam_op_row_tool_sizes"), &[tr!("ui.cam_op_unit_out"), tr!("ui.cam_op_unit_flutes")], |ui, i| {
                if let (Some(text), Some(label)) = (state.boxes.get_mut(i), labels.get(i)) {
                    ui_kit::expr_row_positive(ui, label, text);
                }
            });
        });
    });
    let left = std::mem::replace(&mut state.typing, typing) && !typing;
    if typing {
        state.wrong = None;
    }
    let mut give = None;
    if left && state.typed(doc) {
        let mut sizes = now;
        for (i, label) in labels.iter().enumerate() {
            let (Some(text), Some(size)) = (state.boxes.get_mut(i), sizes.get_mut(i)) else { continue };
            // As it was, or emptied: what the tool has.
            if text.trim().is_empty() || *text == shown(doc, *size) {
                *text = shown(doc, *size);
                continue;
            }
            match form.eval(doc, text, solidcraft_engine::doc::expr::Kind::Length) {
                Ok(mm) if mm.is_finite() && mm > 0.0 => {
                    *size = mm;
                    *text = shown(doc, mm);
                }
                Ok(_) => state.wrong = Some(tr!("ui.cam_op_tool_size_zero", field = label).to_string()),
                Err(e) => state.wrong = Some(tr!("ui.cam_op_bad_value", field = label, reason = &e.to_string()).to_string()),
            }
        }
        give = Some(sizes).filter(|sizes| sizes.iter().zip(&now).any(|(a, b)| (a - b).abs() > SAME));
    }
    if let Some(wrong) = &state.wrong {
        ui_kit::status_line(ui, wrong, ui_kit::StatusTone::Error);
    }
    let others = doc.manufacture.operations_using_tool(&tool.id).len().saturating_sub(usize::from(form.editing.is_some()));
    if others > 0 && state.changed.iter().any(|(was, _)| was.id == tool.id) {
        let count = others.to_string();
        ui_kit::status_line(ui, &tr!("ui.cam_op_tool_sizes_others", tool = &tool_label(doc, tool), count = &count), ui_kit::StatusTone::Dim);
    }
    form.tool_sizes = state;
    if let Some((found, own)) = found.and_then(|f| f.shortest.map(|mm| (f, mm)))
        && let Some(mm) = shortest(app, ui, tool, found, own)
    {
        give = Some([mm, now[1]]);
    }
    give
}

/// The row of the shortest stick-out, `own` in this toolpath; the one to give the tool once pressed.
fn shortest(app: &SolveApp, ui: &mut egui::Ui, tool: &Tool, found: &StickOut, own: f64) -> Option<f64> {
    let doc = &app.session.doc;
    let t = solidcraft_theme::Tokens::get();
    let all = of_tool(app, &tool.id);
    let offer = offer(tool, own, &all);
    let words = tr!("ui.cam_op_stick_out_shortest", value = &shown(doc, offer.mm)).to_string();
    let help = help(doc, tool, found, own, &all, offer);
    let mut press = None;
    let room = room(ui, &words);
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam_op_tip_stick_out"), |ui| {
        ui_kit::with_control_room(ui, room, |ui| {
            ui_kit::row(ui, tr!("ui.cam_tools_column_shortest"), |ui| {
                ui.horizontal(|ui| {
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
