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
    // An NC program's form.
    ("ui.cam.nc.number", "cam_op_number"),
    ("manufacture.post_as.label", "cam_post"),
    ("ui.cam.nc.folder", "folder"),
    ("ui.cam.nc.toolpaths", "cam_trace"),
    ("ui.cam.section_part", "body"),
    ("ui.cam.section_stock", "cam_stock"),
    ("ui.cam.section_part_stock", "cam_stock"),
    ("ui.cam.stock_type", "cam_stock"),
    ("ui.cam.stock_proshop", "cam_stock"),
    ("ui.cam.stock_side", "offset_two_sides"),
    ("ui.cam.stock_height", "axis_normal_to_face"),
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
    ("ui.cam.stock_extra", "measure"),
    ("ui.cam.stock_off_center", "move"),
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
    ("ui.cam.fix_piece_add", "cam_fixture"),
    ("ui.cam.fix_design", "select_bodies"),
    ("ui.cam.fix_parallel_height", "measure"),
    ("ui.cam.section_orientation", "axis"),
    ("ui.cam.tool_axis", "axis_normal_to_face"),
    ("ui.cam.x_axis", "axis_edge"),
    ("ui.cam.section_origin", "origin"),
    ("ui.cam.section_zero", "origin"),
    ("ui.cam.origin_x", "axis_edge"),
    ("ui.cam.origin_y", "axis_edge"),
    ("ui.cam.origin_z", "axis_normal_to_face"),
    ("ui.cam.fix_opening", "offset_two_sides"),
    ("ui.cam.fix_grip", "offset_face"),
    ("ui.cam.fix_on", "cam_fixture"),
    ("ui.cam.fix_offset", "cam_work_offset"),
    ("ui.cam.origin", "origin"),
    ("ui.cam.origin_point", "point"),
    ("ui.cam.zero_is_at", "point_vertex"),
    ("ui.cam.work_offset", "cam_work_offset"),
    ("ui.cam.offset_place", "cam_work_offset"),
    // The Manufacture panel's own sections.
    // Operation forms.
    ("ui.cam_op_name", "rename"),
    ("ui.cam_op_strategy", "cam"),
    ("ui.cam_op_section_tool", "cam_tool"),
    ("ui.cam_op_section_cut", "select_faces_edges"),
    ("ui.cam_op_section_holes", "hole"),
    ("ui.cam_op_section_probe", "cam_probe"),
    ("ui.cam_op_section_depths", "thicken"),
    ("ui.cam_op_section_cycle", "cam_drill"),
    ("ui.cam_op_section_size", "measure"),
    ("ui.cam_op_section_touch", "cam_probe"),
    ("ui.cam_op_section_passes", "pattern_rect"),
    ("ui.cam_tools_column_stick_out", "measure"),
    ("ui.cam_op_row_speed", "spin"),
    ("ui.cam_op_row_feed", "drive"),
    ("ui.cam_op_row_plunge", "presspull"),
    ("ui.cam_op_row_pick", "select_faces_edges"),
    ("ui.cam_op_row_bosses", "boss"),
    ("ui.cam_op_row_holes", "hole"),
    ("ui.cam_op_row_faces", "select_faces_edges"),
    ("ui.cam_op_by_size", "hole"),
    ("ui.cam_op_row_size", "hole"),
    ("ui.cam_op_row_size_boss", "boss"),
    ("ui.cam_op_row_leave", "offset_two_sides"),
    ("ui.cam_op_row_step", "thicken"),
    ("ui.cam_op_row_finish_step", "offset"),
    ("ui.cam_op_row_cusp", "curvature_comb"),
    ("ui.cam_op_row_fixtures", "plane"),
    ("ui.cam_op_line_lead", "arc_tangent"),
    ("ui.cam_op_line_clearance", "plane"),
    ("ui.cam_op_line_note", "drawing_note"),
    ("ui.cam_op_line_groups", "shield"),
    ("ui.cam_op_line_holes", "hole"),
    ("ui.cam_op_line_direction", "turn_around"),
    ("ui.cam_op_line_probe", "cam_probe"),
    ("ui.cam_op_line_thread", "thread"),
    ("ui.cam_op_flow_along", "axis_edge"),
    ("ui.cam_op_blend_from", "axis_edge"),
    ("ui.cam_op_drill_to", "offset_face"),
    ("ui.cam_op_group_2d", "cam_contour"),
    ("ui.cam_op_group_holes", "cam_drill"),
    ("ui.cam_op_group_3d", "cam_adaptive_3d"),
    ("ui.cam_op_group_check", "cam_probe"),
    ("ui.cam_op_surface_sfm", "link"),
    ("ui.cam_op_surface_m_min", "link"),
    ("ui.cam_op_chip_ipt", "link"),
    ("ui.cam_op_chip_ipr", "link"),
    ("ui.cam_op_chip_mm_tooth", "link"),
    ("ui.cam_op_chip_mm_rev", "link"),
    ("ui.cam_op_tool", "cam_tool"),
    ("ui.cam_op_geometry", "select_faces_edges"),
    ("ui.cam_op_boundary", "boundary"),
    ("ui.cam_op_follow", "cam_trace"),
    ("ui.cam_op_follow_edges", "line"),
    ("ui.cam_op_follow_part", "body"),
    ("ui.cam_op_limit_by", "boundary"),
    ("ui.cam_op_box_around", "boundary"),
    ("ui.cam_op_circle_around", "boundary"),
    ("ui.cam_op_limit_faces", "select_faces_edges"),
    ("ui.cam_op_limit_bodies", "body"),
    ("ui.cam_op_limit_chain", "axis_edge"),
    ("ui.cam_op_limit_sketch", "line"),
    ("ui.cam_op_limit_offset", "offset"),
    ("ui.cam_op_limit_x", "measure"),
    ("ui.cam_op_limit_y", "measure"),
    ("ui.cam_op_by_colour", "appearance"),
    ("ui.cam_op_orientation", "axis"),
    ("ui.cam_op_axis_angles", "constraint_angle"),
    ("ui.cam_op_plane_x", "axis_edge"),
    ("ui.cam.fix_clear_row", "plane"),
    ("ui.cam.fix_same_part", "cam_fixture"),
    ("ui.cam.fix_run_order", "list"),
    ("ui.cam_op_clearance", "plane"),
    ("ui.cam_op_retract", "plane_midplane"),
    ("ui.cam_op_engrave_clearance", "plane"),
    ("ui.cam_op_probe_clearance", "plane"),
    ("ui.cam_op_group_clearance", "plane"),
    ("ui.cam_op_top", "offset_face"),
    ("ui.cam_op_bottom", "offset_face"),
    ("ui.cam_op_top_from", "offset_face"),
    ("ui.cam_op_top_offset", "measure"),
    ("ui.cam_op_bottom_from", "offset_face"),
    ("ui.cam_op_bottom_offset", "measure"),
    ("ui.cam_op_clearance_from", "plane"),
    ("ui.cam_op_clearance_offset", "measure"),
    ("ui.cam_op_retract_from", "plane_midplane"),
    ("ui.cam_op_retract_offset", "measure"),
    ("ui.cam_op_face_height", "offset_face"),
    ("ui.cam_op_face_ends", "cam_face"),
    ("ui.cam_op_face_outline", "boundary"),
    ("ui.cam_op_depth", "thicken"),
    ("ui.cam_op_probe_depth", "thicken"),
    ("ui.cam_op_probe_depth_value", "measure"),
    ("ui.cam_op_stepover", "offset"),
    ("ui.cam_op_finish_stepover", "offset"),
    ("ui.cam_op_stepdown", "thicken"),
    ("ui.cam_op_fine_stepdown", "thicken"),
    ("ui.cam_op_corner_to_leave", "fillet"),
    ("ui.cam_op_past_part", "offset"),
    ("ui.cam_op_stop_at_part", "plane"),
    ("ui.cam_op_drill_feed_height", "plane_midplane"),
    ("ui.cam_op_break_through", "cam_drill"),
    ("ui.cam_op_blend_band", "cam_steep_shallow"),
    ("ui.cam_op_blend_extension", "cam_blend"),
    ("ui.cam_op_cap_width", "hole"),
    ("ui.cam_op_rough_passes", "pattern_rect"),
    ("ui.cam_op_finish_passes", "pattern_rect"),
    ("ui.cam_op_trim_to_stock", "trim"),
    ("ui.cam_op_repeat_finish", "offset"),
    ("ui.cam_op_between_passes", "cam_adaptive_3d"),
    ("ui.cam_op_tab_count", "pattern_rect"),
    ("ui.cam_op_tab_width", "measure"),
    ("ui.cam_op_row_tab_size", "measure"),
    ("ui.cam_op_tab_height", "offset_face"),
    ("ui.cam_op_radial_passes", "pattern_rect"),
    ("ui.cam_op_fixture_wall", "offset_two_sides"),
    ("ui.cam_op_fixture_floor", "offset_face"),
    ("ui.cam_op_radial_stock", "offset_two_sides"),
    ("ui.cam_op_axial_stock", "offset_face"),
    ("ui.cam_op_axial_offset", "offset_face"),
    ("ui.cam_op_tip_offset", "offset_face"),
    ("ui.cam_op_spindle", "spin"),
    ("ui.cam_op_cutting_feed_unit", "drive"),
    ("ui.cam_op_plunge_feed_unit", "presspull"),
    ("ui.cam_op_row_free_feed", "drive"),
    ("ui.cam_op_free_feed_unit", "drive"),
    ("ui.cam_op_probe_feed_unit", "cam_probe"),
    ("ui.cam_op_coolant", "dots"),
    ("ui.cam_op_compensation", "offset_symmetric"),
    ("ui.cam_op_direction", "turn_around"),
    ("ui.cam_op_lead_radius", "arc_tangent"),
    ("ui.cam_op_ramp_angle", "plane_angle"),
    ("ui.cam_op_slope", "draft"),
    ("ui.cam_op_slopes", "draft"),
    ("ui.cam_op_shallow_passes", "cam_parallel"),
    ("ui.cam_op_parallel_angle", "constraint_angle"),
    ("ui.cam_op_face_direction", "axis_edge"),
    ("ui.cam_op_finish_depth", "offset_face"),
    ("ui.cam_op_angle", "constraint_angle"),
    ("ui.cam_op_tolerance", "compare"),
    ("ui.cam_op_cycle", "cam_drill"),
    ("ui.cam_op_peck", "cam_drill"),
    ("ui.cam_op_dwell", "timeline_stop"),
    ("ui.cam_op_hole_from", "hole"),
    ("ui.cam_op_hole_to", "hole"),
    ("ui.cam_op_hole_chamfer_by", "chamfer"),
    ("ui.cam_op_spot_edge", "chamfer"),
    ("ui.cam_op_chamfer_width", "chamfer"),
    ("ui.cam_op_tap_size", "thread"),
    ("ui.cam_op_thread", "thread"),
    ("ui.cam_op_thread_series", "thread"),
    ("ui.cam_op_thread_size", "thread"),
    ("ui.cam_op_major", "thread"),
    ("ui.cam_op_pitch", "thread"),
    ("ui.cam_op_thread_on", "thread"),
    ("ui.cam_op_thread_top", "thread"),
    ("ui.cam_op_row_thread_z", "thread"),
    ("ui.cam_op_thread_bottom", "thread"),
    ("ui.cam_op_thread_depth", "thread"),
    ("ui.cam_op_hand", "coil"),
    ("ui.cam_op_starts", "coil"),
    ("ui.cam_op_bore_on", "cam_bore"),
    ("ui.cam_op_bore_finish", "cam_bore"),
    ("ui.cam_op_bore_pitch", "cam_bore"),
    ("ui.cam_op_engrave_text", "text"),
    ("ui.cam_op_engrave_what", "cam_engrave"),
    ("ui.cam_op_letter_height", "text"),
    ("ui.cam_op_digits", "text"),
    ("ui.cam_op_group_role", "feature_group"),
    ("ui.cam_op_group_offset", "feature_group"),
    ("ui.cam_op_heavy_bite", "cam_adaptive"),
    ("ui.cam_op_optimal_load", "cam_adaptive"),
    ("ui.cam_op_teeth_per_step", "cam_adaptive"),
    ("ui.cam_op_overtravel", "cam_probe"),
    ("ui.cam_op_probe_kind", "cam_probe"),
    ("ui.cam_op_probe_offset", "cam_probe"),
    ("ui.cam_op_probe_null_band", "cam_probe"),
    ("ui.cam_op_probe_after", "cam_probe_geometry"),
    ("ui.cam_op_probe_limit", "cam_tool"),
    ("ui.cam_op_probe_size_tolerance", "cam_probe_geometry"),
    ("ui.cam_op_probe_stock_left", "cam_probe_geometry"),
    ("ui.cam_op_probe_update_tool_pick", "cam_tool"),
    ("ui.cam_op_start_x", "point"),
    ("ui.cam_op_start_y", "point"),
    ("ui.cam_op_cusp", "curvature_comb"),
    ("ui.cam_op_cusp_walls", "curvature_comb"),
    ("ui.cam_op_more", "settings"),
    // Tool form, and the speeds and feeds rows it shares with the operation forms.
    ("ui.cam_tool_number", "cam_op_number"),
    ("ui.cam_tool_kind", "cam_tool"),
    ("ui.cam_tool_description", "text"),
    ("ui.cam_tool_flutes", "coil"),
    ("ui.cam_tool_centre_cutting", "cam_drill"),
    ("ui.cam_tools_group_sizes", "measure"),
    ("ui.cam_tools_link_field_presets", "cam_generate"),
    ("ui.cam_tools_group_holder", "cylinder"),
    ("ui.cam_tools_speed", "spin"),
    ("ui.cam_tools_feed", "drive"),
    ("ui.cam_tools_column_holder", "cylinder"),
    ("ui.cam_tools_column_used_by", "cam"),
    ("ui.cam_feeds_sfm", "spin"),
    ("ui.cam_feeds_m_min", "spin"),
    ("ui.cam_feeds_ipm", "drive"),
    ("ui.cam_feeds_mm_min", "drive"),
    ("ui.cam_feeds_ipt", "gear"),
    ("ui.cam_feeds_mm_tooth", "gear"),
    ("ui.cam_feeds_ipr", "spun"),
    ("ui.cam_feeds_mm_rev", "spun"),
    // Dropdown options: operation forms.
    ("ui.cam_op_strategy_adaptive", "cam_adaptive"),
    ("ui.cam_op_strategy_adaptive3d", "cam_adaptive_3d"),
    ("ui.cam_op_strategy_bore", "cam_bore"),
    ("ui.cam_op_strategy_chamfer", "cam_chamfer"),
    ("ui.cam_op_strategy_contour", "cam_contour"),
    ("ui.cam_op_strategy_contour3d", "cam_contour_3d"),
    ("ui.cam_op_strategy_drill", "cam_drill"),
    ("ui.cam_op_strategy_engrave", "cam_engrave"),
    ("ui.cam_op_strategy_face", "cam_face"),
    ("ui.cam_op_strategy_flow", "cam_flow"),
    ("ui.cam_op_strategy_blend", "cam_blend"),
    ("ui.cam_op_strategy_parallel", "cam_parallel"),
    ("ui.cam_op_strategy_pocket", "cam_pocket"),
    ("ui.cam_op_strategy_probe", "cam_probe"),
    ("ui.cam_op_strategy_probe_geometry", "cam_probe_geometry"),
    ("ui.cam_op_strategy_slot", "cam_slot"),
    ("ui.cam_op_strategy_steep_shallow", "cam_steep_shallow"),
    ("ui.cam_op_strategy_thread_mill", "cam_thread_mill"),
    ("ui.cam_op_strategy_trace", "cam_trace"),
    ("ui.cam_op_coolant_off", "close"),
    ("ui.cam_op_coolant_flood", "dots"),
    ("ui.cam_op_coolant_mist", "dots"),
    ("ui.cam_op_coolant_air", "dots"),
    ("ui.cam_op_coolant_through", "cam_tool"),
    ("ui.cam_op_cycle_drill", "cam_drill"),
    ("ui.cam_op_cycle_peck", "cam_drill"),
    ("ui.cam_op_cycle_chip_break", "cam_drill"),
    ("ui.cam_op_cycle_bore", "cam_bore"),
    ("ui.cam_op_cycle_tap", "thread"),
    ("ui.cam_op_direction_climb", "spin"),
    ("ui.cam_op_direction_conventional", "reverse_normal"),
    ("ui.cam_op_direction_both", "swap"),
    ("ui.cam_op_side_inside", "boundary_fill"),
    ("ui.cam_op_side_outside", "offset"),
    ("ui.cam_op_side_on", "line"),
    ("ui.cam_op_hand_right", "coil"),
    ("ui.cam_op_hand_left", "reverse_normal"),
    ("ui.cam_op_probe_bore", "cam_bore"),
    ("ui.cam_op_probe_boss", "boss"),
    ("ui.cam_op_probe_corner_external", "corner_join"),
    ("ui.cam_op_probe_corner_internal", "corner_join"),
    ("ui.cam_op_probe_pocket_x", "cam_pocket"),
    ("ui.cam_op_probe_pocket_y", "cam_pocket"),
    ("ui.cam_op_probe_rect_boss", "boss"),
    ("ui.cam_op_probe_rect_pocket", "cam_pocket"),
    ("ui.cam_op_probe_surface_x", "plane"),
    ("ui.cam_op_probe_surface_y", "plane"),
    ("ui.cam_op_probe_surface_z", "plane"),
    ("ui.cam_op_probe_web_x", "rib"),
    ("ui.cam_op_probe_web_y", "rib"),
    ("ui.cam_op_probe_after_check", "cam_probe_geometry"),
    ("ui.cam_op_probe_after_correct", "cam_tool"),
    ("ui.cam_op_compensation_computer", "offset_symmetric"),
    ("ui.cam_op_thread_inside", "hole"),
    ("ui.cam_op_thread_outside", "cylinder"),
    ("ui.cam_op_hole_chamfer_by_width", "chamfer"),
    ("ui.cam_op_hole_chamfer_by_diameter", "measure"),
    ("ui.cam_op_group_cut", "cut"),
    ("ui.cam_op_group_avoid", "shield"),
    // Dropdown options: setup form.
    ("ui.cam.origin_design", "origin"),
    ("ui.cam.origin_model", "body"),
    ("ui.cam.origin_stock", "cam_stock"),
    ("ui.cam.stock_relative_box", "box"),
    ("ui.cam.stock_fixed_box", "box"),
    ("ui.cam.stock_relative_cylinder", "cylinder"),
    ("ui.cam.stock_fixed_cylinder", "cylinder"),
    ("ui.cam.stock_relative_tube", "pipe"),
    ("ui.cam.stock_fixed_tube", "pipe"),
    ("ui.cam.stock_relative_dovetail", "cam_dovetail"),
    ("ui.cam.stock_fixed_dovetail", "cam_dovetail"),
    ("ui.cam.stock_body", "body"),
    ("ui.cam.stock_casting", "cam_stock"),
    ("ui.cam.casting_measured", "measure"),
    ("ui.cam.casting_measured_diameter", "cylinder"),
    ("ui.cam.casting_extra", "offset_face"),
    ("ui.cam.casting_same_size", "hole"),
    ("ui.cam.casting_changes", "cam_stock"),
    ("ui.cam.stock_from_setup", "cam_setup"),
    // Dropdown options: tool types.
    ("ui.cam_tool_kind_flat_end_mill", "cylinder"),
    ("ui.cam_tool_kind_ball_end_mill", "sphere"),
    ("ui.cam_tool_kind_face_mill", "cylinder"),
    ("ui.cam_tool_kind_lollipop_mill", "sphere"),
    ("ui.cam_tool_kind_chamfer_mill", "chamfer"),
    ("ui.cam_tool_kind_counter_sink", "chamfer"),
    ("ui.cam_tool_kind_spot_drill", "chamfer"),
    ("ui.cam_tool_kind_center_drill", "chamfer"),
    ("ui.cam_tool_kind_tapered_mill", "cone"),
    ("ui.cam_tool_kind_dovetail_mill", "cam_dovetail"),
    ("ui.cam_tool_kind_slot_mill", "slot"),
    ("ui.cam_tool_kind_thread_mill", "cam_thread_mill"),
    ("ui.cam_tool_kind_tap", "thread"),
    ("ui.cam_tool_kind_drill", "cam_drill"),
    ("ui.cam_tool_kind_reamer", "cam_bore"),
    ("ui.cam_tool_kind_boring_bar", "cam_bore"),
    ("ui.cam_tool_kind_counter_bore", "hole"),
    ("ui.cam_tool_kind_probe", "cam_probe"),
    ("ui.cam_tool_kind_other", "cam_tool"),
    // Check boxes.
    ("ui.cam.colour_by_feed", "appearance"),
    ("ui.cam.show_stock", "cam_stock"),
    ("ui.cam.show_toolpaths", "eye"),
    ("ui.cam.template_default", "cam_template"),
    ("ui.cam.template_replace", "cam_template"),
    ("ui.cam_op_colour_only", "appearance"),
    ("ui.cam_op_hole_chamfer", "chamfer"),
    ("ui.cam_op_probe_on", "cam_stock"),
    ("ui.cam_op_ramp", "plane_angle"),
    ("ui.cam_op_row_ramp", "plane_angle"),
    ("ui.cam_op_rigid", "thread"),
    ("ui.cam_op_sharp_corners", "corner_join"),
    ("ui.cam_op_single_edges", "line"),
    ("ui.cam_op_spring_pass", "offset"),
    ("ui.cam_op_step_up", "thicken"),
    ("ui.cam_op_both_ways", "swap"),
    ("ui.cam_op_cover_undrilled", "hole"),
    ("ui.cam_op_probe_print", "text"),
    ("ui.cam_op_from_outside", "boundary"),
    ("ui.cam_op_blend_turned", "turn_around"),
    ("ui.cam_op_light_cuts", "drive"),
    ("ui.cam_op_light_cuts_to", "drive"),
    ("ui.cam_op_new_passes", "cam_adaptive"),
    ("ui.cam_op_flats", "plane"),
    ("ui.cam_op_tip_through", "cam_drill"),
    ("ui.cam_op_cap_holes", "hole"),
    ("ui.cam_op_spiral", "coil"),
    ("ui.cam_op_ramp_walls", "coil"),
    ("ui.cam_op_trace_chamfer", "chamfer"),
    ("ui.cam_op_tabs", "thicken"),
    ("ui.cam_op_tab_ramp", "plane_angle"),
    ("ui.cam_tool_manual_change", "cam_tool"),
    // Preferences > Manufacture, My defaults.
    ("prefs.manufacture.mine", "star"),
    ("prefs.manufacture.mine_every", "cam"),
    ("prefs.manufacture.mine_setup", "cam_setup"),
    ("ui.cam_my_light_cuts", "drive"),
];

/// The table in the current language.
#[derive(Default)]
struct Shown {
    /// The language it was built in (and whether labels are given back unchanged): built again
    /// when that changes. Not one key's words: "Name" is the same in English and German (Vera).
    first: String,
    /// Plain labels: words -> icon.
    words: HashMap<String, &'static str>,
    /// Labels with a filled-in value such as "Cutting feed ({unit}/min)": the words before
    /// and after the value.
    filled: Vec<(String, String, &'static str)>,
}

thread_local! {
    static SHOWN: RefCell<Shown> = RefCell::new(Shown::default());
}

/// The picture for a label or heading whose shown words are `text`, for
/// `ui_kit::with_label_icons`.
pub(crate) fn for_label(text: &str) -> Option<&'static str> {
    SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        let first = format!("{}:{}:{}", solidcraft_ui_text::language(), solidcraft_ui_text::labels_resolved(), solidcraft_ui_text::says_operation());
        if shown.first != first || shown.words.is_empty() {
            let mut fresh = Shown { first, ..Shown::default() };
            for (key, icon) in LABELS {
                let words = solidcraft_ui_text::tr_by_id(key).trim();
                match (words.find('{'), words.rfind('}')) {
                    (Some(open), Some(close)) if open < close => {
                        fresh.filled.push((words[..open].to_string(), words[close + 1..].to_string(), *icon));
                    }
                    _ => {
                        fresh.words.insert(words.to_string(), *icon);
                    }
                }
            }
            *shown = fresh;
        }
        let text = text.trim();
        shown.words.get(text).copied().or_else(|| {
            shown
                .filled
                .iter()
                .find(|(before, after, _)| {
                    text.len() > before.len() + after.len() && text.starts_with(before.as_str()) && text.ends_with(after.as_str())
                })
                .map(|(_, _, icon)| *icon)
        })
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
    fn the_same_words_never_get_two_pictures() {
        crate::i18n::install();
        let mut by_words: std::collections::HashMap<&str, (&str, &str)> = std::collections::HashMap::new();
        for (key, icon) in LABELS {
            let words = solidcraft_ui_text::tr_by_id(key).trim();
            if let Some((other, was)) = by_words.insert(words, (key, icon)) {
                assert_eq!(was, *icon, "{key} and {other} both read {words:?} but want different pictures");
            }
        }
    }

    #[test]
    fn a_label_is_found_by_its_shown_words_and_others_are_left_alone() {
        crate::i18n::install();
        assert_eq!(for_label(solidcraft_ui_text::tr_by_id("ui.cam.machine")), Some("cam_machine"));
        assert_eq!(for_label(&format!(" {} ", solidcraft_ui_text::tr_by_id("ui.cam.work_offset"))), Some("cam_work_offset"));
        assert_eq!(for_label("Not a Manufacture label"), None);
        // A label with a value filled in is found by the words around the value.
        let feed = solidcraft_ui_text::tr_by_id("ui.cam_op_cutting_feed_unit").replace("{unit}", "in");
        assert_eq!(for_label(&feed), Some("drive"));
    }

    /// Switching language between two that share the first key's words ("Name" in English and
    /// German) still builds the table again.
    #[test]
    fn a_language_change_finds_the_labels_in_the_new_language() {
        crate::i18n::install();
        let english = for_label(solidcraft_ui_text::tr_by_id("ui.cam.machine"));
        let _de = solidcraft_ui_text::scope("de");
        let german = solidcraft_ui_text::tr_by_id("ui.cam.machine");
        assert_ne!(german, "Machine", "the German catalog has its own word");
        assert_eq!(for_label(german), english);
    }
}
