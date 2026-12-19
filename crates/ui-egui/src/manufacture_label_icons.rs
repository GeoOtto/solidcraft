//! The small pictures in front of the Manufacture forms' section headings and field labels
//! (George, 2026-12-17: "when i say I want icons for everything i mean these too ... in all
//! menues"). Words alone blend together for him; a picture reads at a glance.
//!
//! One table, by message key, so the same label shows the same picture in every form and
//! every language. A label the table does not know is drawn as before.

use std::cell::RefCell;
use std::collections::HashMap;

/// `(message key, icon)`: the label's words in the current language get the icon.
const LABELS: &[(&str, &str)] = &[
    // The setup form, top to bottom.
    ("ui.cam.name", "rename"),
    ("ui.cam.op_number", "cam_op_number"),
    ("ui.cam.machine", "cam_machine"),
    ("ui.cam.section_part", "body"),
    ("ui.cam.section_stock", "cam_stock"),
    ("ui.cam.stock_type", "cam_stock"),
    ("ui.cam.stock_side", "offset_two_sides"),
    ("ui.cam.stock_top", "offset_face"),
    ("ui.cam.stock_bottom", "offset_face"),
    ("ui.cam.stock_round_to", "rect_rounded"),
    ("ui.cam.stock_size_x", "measure"),
    ("ui.cam.stock_size_y", "measure"),
    ("ui.cam.stock_size_z", "measure"),
    ("ui.cam.stock_diameter", "cylinder"),
    ("ui.cam.stock_inner_diameter", "cylinder"),
    ("ui.cam.stock_length", "measure"),
    ("ui.cam.stock_fixed_top", "offset_face"),
    ("ui.cam.stock_body_pick", "body"),
    ("ui.cam.stock_setup_pick", "cam_setup"),
    ("ui.cam.tenon_width", "cam_dovetail"),
    ("ui.cam.tenon_height", "cam_dovetail"),
    ("ui.cam.tenon_angle", "cam_dovetail"),
    ("ui.cam.tenon_along", "cam_dovetail"),
    ("ui.cam.material", "material"),
    ("ui.cam.material_text", "text"),
    ("ui.cam.fix_heading", "cam_fixture"),
    ("ui.cam.fix_library", "library"),
    ("ui.cam.fix_add_pick", "cam_fixture"),
    ("ui.cam.fix_design", "select_bodies"),
    ("ui.cam.section_orientation", "axis"),
    ("ui.cam.tool_axis", "axis_normal_to_face"),
    ("ui.cam.x_axis", "axis_edge"),
    ("ui.cam.section_origin", "origin"),
    ("ui.cam.origin", "origin"),
    ("ui.cam.origin_point", "point"),
    ("ui.cam.zero_is_at", "point_vertex"),
    ("ui.cam.work_offset", "cam_work_offset"),
    ("ui.cam.offset_place", "cam_work_offset"),
    // The Manufacture panel's own sections.
    ("ui.cam.tools", "cam_tool"),
    ("ui.cam.toolpaths", "cam_generate"),
];

thread_local! {
    /// The table in the current language: (the language it was built in, words -> icon). Built
    /// again when the language changes, or a surface gives labels back unchanged (Verify Vera:
    /// keyed on one key's words, English and German "Name" kept the old table).
    static SHOWN: RefCell<(String, HashMap<String, &'static str>)> = RefCell::new((String::new(), HashMap::new()));
}

/// The picture for a label or heading whose shown words are `text`, for
/// `ui_kit::with_label_icons`.
pub(crate) fn for_label(text: &str) -> Option<&'static str> {
    SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        let first = format!("{}:{}", solidcraft_ui_text::language(), solidcraft_ui_text::labels_resolved());
        if shown.0 != first || shown.1.is_empty() {
            shown.0 = first;
            shown.1 = LABELS.iter().map(|(key, icon)| (solidcraft_ui_text::tr_by_id(key).trim().to_string(), *icon)).collect();
        }
        shown.1.get(text.trim()).copied()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_label_picture_has_artwork_and_each_key_is_listed_once() {
        let mut seen = std::collections::HashSet::new();
        for (key, icon) in LABELS {
            assert!(seen.insert(*key), "{key} is listed twice");
            assert!(!solidcraft_look::icons::SET.resolve(icon).placeholder, "{key}: {icon} has no artwork");
        }
    }

    #[test]
    fn a_label_is_found_by_its_shown_words_and_others_are_left_alone() {
        assert_eq!(for_label(solidcraft_ui_text::tr_by_id("ui.cam.machine")), Some("cam_machine"));
        assert_eq!(for_label(&format!(" {} ", solidcraft_ui_text::tr_by_id("ui.cam.work_offset"))), Some("cam_work_offset"));
        assert_eq!(for_label("Not a Manufacture label"), None);
    }

    /// Switching language between two that share the first key's words ("Name" in English and
    /// German) still builds the table again.
    #[test]
    fn a_language_change_finds_the_labels_in_the_new_language() {
        let english = for_label(solidcraft_ui_text::tr_by_id("ui.cam.machine"));
        let _de = solidcraft_ui_text::scope("de");
        let german = solidcraft_ui_text::tr_by_id("ui.cam.machine");
        assert_ne!(german, "Machine", "the German catalog has its own word");
        assert_eq!(for_label(german), english);
    }
}
