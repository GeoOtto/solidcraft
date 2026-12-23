//! A tool's length (H) and diameter (D) offsets against its T number: they go with the T number
//! when a tool is put at another one, and one that stands apart is marked in red with both numbers,
//! since the program would then call another tool's length or diameter.

use serde_json::{Value, json};

use crate::ui_kit;

const KEYS: [(&str, char); 2] = [("length_offset", 'H'), ("diameter_offset", 'D')];

/// Put `tool` at T number `n`. Its H and D go with the T number, unless `was` (the tool as it
/// stood) held one at a number of its own: then that one is kept.
pub fn set_number(tool: &mut Value, was: &Value, n: u32) {
    for (key, _) in KEYS {
        tool[key] = if was[key].is_null() || was[key] == was["number"] { json!(n) } else { was[key].clone() };
    }
    tool["number"] = json!(n);
}

/// Set the tool's H and D to its T number.
pub fn follow(tool: &mut Value) {
    for (key, _) in KEYS {
        tool[key] = tool["number"].clone();
    }
}

/// The offsets that are not the tool's T number, as the program calls them (`H5 D5`), or `None`
/// when both are.
pub fn apart(tool: &Value) -> Option<String> {
    let n = tool["number"].as_u64()?;
    let words: Vec<String> =
        KEYS.iter().filter_map(|(key, letter)| tool[*key].as_u64().filter(|o| *o != n).map(|o| format!("{letter}{o}"))).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The sentence for a tool whose offsets stand apart, with both numbers.
pub fn words(tool: &Value) -> Option<String> {
    apart(tool).map(|offsets| tr!("ui.cam_tool_offsets_apart", offsets = &offsets, number = &tool["number"].to_string()).to_string())
}

/// A tool's name on its line, drawn by `name`, with the offsets that stand apart in red at the
/// line's right end. The name gives way to the mark, so a narrow panel never cuts the mark off.
/// Returns where the mark is.
pub fn marked(ui: &mut egui::Ui, tool: &Value, name: impl FnOnce(&mut egui::Ui)) -> Option<egui::Rect> {
    let Some(offsets) = apart(tool) else {
        name(ui);
        return None;
    };
    let t = solidcraft_theme::Tokens::get();
    let mark = egui::RichText::new(&offsets).size(t.font_label).color(t.error);
    let width = ui.painter().layout_no_wrap(offsets.clone(), egui::FontId::proportional(t.font_label), t.error).size().x.ceil();
    let left = (ui.available_width() - width - ui.spacing().item_spacing.x).max(0.0);
    let row = egui::vec2(left, ui_kit::row_height());
    ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(left);
        name(ui);
    });
    Some(ui.add(egui::Label::new(mark).extend()).rect)
}

/// The red sentence, and the button that sets H and D to the T number. Returns whether it was
/// clicked. Draws nothing for a tool whose offsets are its T number.
pub fn note(ui: &mut egui::Ui, tool: &Value) -> bool {
    let Some(words) = words(tool) else { return false };
    ui_kit::status_line(ui, &words, ui_kit::StatusTone::Error);
    let label = tr!("ui.cam_tool_offsets_follow", number = &tool["number"].to_string());
    ui_kit::icon_label_button(ui, &label, "edit", true, false).on_hover_text(tr!("ui.cam_tool_offsets_follow_help")).clicked()
}
