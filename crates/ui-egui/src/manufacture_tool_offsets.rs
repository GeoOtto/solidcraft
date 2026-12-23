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

/// The red mark on a tool's line: the offsets that stand apart.
pub fn mark(ui: &mut egui::Ui, tool: &Value) {
    if let Some(offsets) = apart(tool) {
        ui_kit::status_line(ui, &offsets, ui_kit::StatusTone::Error);
    }
}

/// The red sentence, and the button that sets H and D to the T number. Returns whether it was
/// clicked. Draws nothing for a tool whose offsets are its T number.
pub fn note(ui: &mut egui::Ui, tool: &Value) -> bool {
    let Some(words) = words(tool) else { return false };
    ui_kit::status_line(ui, &words, ui_kit::StatusTone::Error);
    let label = tr!("ui.cam_tool_offsets_follow", number = &tool["number"].to_string());
    ui_kit::icon_label_button(ui, &label, "edit", true, false).on_hover_text(tr!("ui.cam_tool_offsets_follow_help")).clicked()
}
