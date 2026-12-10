//! Manufacture preferences: the shop's starting values for new CAM operations (plan "Lean forms
//! and shop defaults", 2026-12-10). A new operation copies them when it is made
//! ([`crate::manufacture_defaults::ShopDefaults`]); nothing that cuts, posts or simulates reads
//! them. Lengths show in the shop's unit (Design > units for new designs) and are kept in mm.
use super::*;

/// mm in one shown unit: 25.4 when the shop works in inches.
fn unit_mm(app: &SolveApp) -> f64 {
    if app.preferences.default_units == "in" { 25.4 } else { 1.0 }
}

pub(super) fn show(app: &mut SolveApp, ui: &mut egui::Ui) {
    ui_kit::settings_page(ui, |ui| {
        let t = Tokens::get();
        let labels = t.space_24 * 8.0;
        ui_kit::settings_heading(ui, tr!(app, "prefs.structure.manufacture"), tr!(app, "prefs.manufacture.note"));
        ui_kit::settings_section(ui, "cam_libraries", tr!(app, "prefs.manufacture.libraries"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                folder_row(ui, app, "prefs.manufacture.tool_library", "cam_tool_library", |p| &mut p.cam_tool_library);
                folder_row(ui, app, "prefs.manufacture.fixture_library", "cam_fixture_library", |p| &mut p.cam_fixture_library);
            });
        });
        ui_kit::settings_section(ui, "cam_heights", tr!(app, "prefs.manufacture.heights"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                length_row(ui, app, "prefs.manufacture.clearance_above", "cam_clearance_above", |p| &mut p.cam_clearance_above, 254.0);
                length_row(ui, app, "prefs.manufacture.retract_above", "cam_retract_above", |p| &mut p.cam_retract_above, 254.0);
                length_row(ui, app, "prefs.manufacture.lead_radius", "cam_lead_radius", |p| &mut p.cam_lead_radius, 254.0);
                number_row(ui, app, "prefs.manufacture.ramp_angle", "cam_ramp_angle", |p| &mut p.cam_ramp_angle, 0.1..=90.0, "deg");
            });
        });
        ui_kit::settings_section(ui, "cam_2d", tr!(app, "prefs.manufacture.cutting"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                length_row(ui, app, "prefs.manufacture.finish_stepover", "cam_finish_stepover", |p| &mut p.cam_finish_stepover, 254.0);
                length_row(ui, app, "prefs.manufacture.chamfer_tip_offset", "cam_chamfer_tip_offset", |p| &mut p.cam_chamfer_tip_offset, 25.4);
                number_row(ui, app, "prefs.manufacture.drill_dwell", "cam_drill_dwell", |p| &mut p.cam_drill_dwell, 0.0..=60.0, "s");
                let options = [tr!(app, "prefs.manufacture.heavy_bite_slow"), tr!(app, "prefs.manufacture.heavy_bite_even")];
                let response = ui_kit::choice_row(
                    ui,
                    tr!(app, "prefs.manufacture.heavy_bite"),
                    "prefs_cam_heavy_bite",
                    &mut app.preferences.cam_heavy_bite,
                    &options,
                )
                .backing_on_hover_text(tr!(app, "prefs.manufacture.heavy_bite_help"));
                crate::scenario::publish_target("prefs:cam_heavy_bite", response.rect);
                ui_kit::settings_row_help(
                    ui,
                    tr!(app, "prefs.manufacture.bore_finish_turns"),
                    tr!(app, "prefs.manufacture.bore_finish_turns_help"),
                    |ui| {
                        let response = ui_kit::settings_whole_number(ui, &mut app.preferences.cam_bore_finish_turns, 1..=20);
                        crate::scenario::publish_target("prefs:cam_bore_finish_turns", response.rect);
                    },
                );
            });
            check_row(ui, app, "prefs.manufacture.rigid_tap", "cam_rigid_tap", |p| &mut p.cam_rigid_tap);
            check_row(ui, app, "prefs.manufacture.spring_pass", "cam_spring_pass", |p| &mut p.cam_spring_pass);
        });
        ui_kit::settings_section(ui, "cam_3d", tr!(app, "prefs.manufacture.surfaces"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                number_row(ui, app, "prefs.manufacture.steep_angle", "cam_steep_angle", |p| &mut p.cam_steep_angle, 1.0..=89.0, "deg");
            });
        });
        ui_kit::settings_section(ui, "cam_probe_engrave", tr!(app, "prefs.manufacture.probing_engraving"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                length_row(ui, app, "prefs.manufacture.probe_clearance", "cam_probe_clearance", |p| &mut p.cam_probe_clearance, 254.0);
                length_row(ui, app, "prefs.manufacture.engrave_height", "cam_engrave_height", |p| &mut p.cam_engrave_height, 254.0);
                length_row(ui, app, "prefs.manufacture.engrave_depth", "cam_engrave_depth", |p| &mut p.cam_engrave_depth, 25.4);
                length_row(ui, app, "prefs.manufacture.engrave_clearance", "cam_engrave_clearance", |p| &mut p.cam_engrave_clearance, 254.0);
                feed_row(ui, app, "prefs.manufacture.engrave_feed", "cam_engrave_feed", |p| &mut p.cam_engrave_feed);
                feed_row(ui, app, "prefs.manufacture.engrave_plunge", "cam_engrave_plunge", |p| &mut p.cam_engrave_plunge);
            });
        });
    });
}

/// The help text of a row: its id with `_help`.
fn help(app: &SolveApp, label: &str) -> String {
    app.tr_by_id(&format!("{label}_help")).to_string()
}

/// A folder path, typed (the forms' Choose buttons set it too).
fn folder_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut Prefs) -> &mut String) {
    let tip = help(app, label);
    ui_kit::settings_row_help(ui, app.tr_by_id(label), &tip, |ui| {
        let hint = app.tr_by_id("prefs.manufacture.folder_none").to_string();
        let (_, response) = ui_kit::text_field_reserving(ui, field(&mut app.preferences), &hint, 0.0);
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
    });
}

/// A length kept in mm, shown and typed in the shop's unit.
fn length_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut Prefs) -> &mut f64, max_mm: f64) {
    let k = unit_mm(app);
    let suffix = if k == 1.0 { "mm" } else { "in" };
    let tip = help(app, label);
    ui_kit::settings_row_help(ui, app.tr_by_id(label), &tip, |ui| {
        let mut shown = *field(&mut app.preferences) / k;
        let speed = if k == 1.0 { 0.1 } else { 0.001 };
        let response = ui_kit::settings_number(ui, &mut shown, 0.0..=max_mm / k, speed);
        if response.changed() && shown.is_finite() {
            *field(&mut app.preferences) = shown * k;
        }
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, suffix, ui_kit::Text::Inline);
    });
}

/// A feed kept in mm/min, shown in in/min or mm/min.
fn feed_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut Prefs) -> &mut f64) {
    let k = unit_mm(app);
    let suffix = if k == 1.0 { "mm/min" } else { "in/min" };
    let tip = help(app, label);
    ui_kit::settings_row_help(ui, app.tr_by_id(label), &tip, |ui| {
        let mut shown = *field(&mut app.preferences) / k;
        let response = ui_kit::settings_number(ui, &mut shown, 1.0 / k..=100000.0 / k, 0.1);
        if response.changed() && shown.is_finite() {
            *field(&mut app.preferences) = shown * k;
        }
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, suffix, ui_kit::Text::Inline);
    });
}

/// A plain number with its unit (degrees, seconds).
fn number_row(
    ui: &mut egui::Ui,
    app: &mut SolveApp,
    label: &str,
    key: &str,
    field: fn(&mut Prefs) -> &mut f64,
    range: std::ops::RangeInclusive<f64>,
    suffix: &str,
) {
    let tip = help(app, label);
    ui_kit::settings_row_help(ui, app.tr_by_id(label), &tip, |ui| {
        let response = ui_kit::settings_number(ui, field(&mut app.preferences), range, 0.1);
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, suffix, ui_kit::Text::Inline);
    });
}

/// A tick box with its hover help.
fn check_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut Prefs) -> &mut bool) {
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    let response = ui_kit::checkbox(ui, &text, field(&mut app.preferences)).backing_on_hover_text(tip);
    crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
}

/// Why the control channel refuses a new value, if it is outside what the page accepts.
pub(super) fn refused(p: &Prefs) -> Option<String> {
    macro_rules! check {
        ($($field:ident),*) => {$(
            if !accepted::$field(p) {
                return Some(format!("`{}` is outside what Preferences > Manufacture accepts", stringify!($field)));
            }
        )*};
    }
    check!(
        cam_bore_finish_turns,
        cam_chamfer_tip_offset,
        cam_clearance_above,
        cam_drill_dwell,
        cam_engrave_clearance,
        cam_engrave_depth,
        cam_engrave_feed,
        cam_engrave_height,
        cam_engrave_plunge,
        cam_finish_stepover,
        cam_heavy_bite,
        cam_lead_radius,
        cam_probe_clearance,
        cam_ramp_angle,
        cam_retract_above,
        cam_steep_angle
    );
    None
}

/// Put back the default of any value outside what the page accepts (an edited or damaged file).
pub(super) fn accept(p: &mut Prefs) {
    let d = Prefs::default();
    macro_rules! keep {
        ($($field:ident),*) => {$(
            if !accepted::$field(p) {
                p.$field = d.$field;
            }
        )*};
    }
    keep!(
        cam_bore_finish_turns,
        cam_chamfer_tip_offset,
        cam_clearance_above,
        cam_drill_dwell,
        cam_engrave_clearance,
        cam_engrave_depth,
        cam_engrave_feed,
        cam_engrave_height,
        cam_engrave_plunge,
        cam_finish_stepover,
        cam_heavy_bite,
        cam_lead_radius,
        cam_probe_clearance,
        cam_ramp_angle,
        cam_retract_above,
        cam_steep_angle
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page starts where the forms did before their defaults moved here (George's inch
    /// heights, his G47 engraving numbers, ramp 3 deg when ticked, steep 30 deg).
    #[test]
    fn the_shop_defaults_start_where_the_forms_did() {
        let p = Prefs::default();
        assert_eq!((p.cam_clearance_above, p.cam_retract_above), (0.4 * 25.4, 0.2 * 25.4));
        assert_eq!((p.cam_ramp_angle, p.cam_steep_angle, p.cam_finish_stepover), (3.0, 30.0, 0.254));
        assert_eq!((p.cam_engrave_height, p.cam_engrave_depth, p.cam_engrave_clearance), (3.175, 0.127, 2.54));
        assert_eq!((p.cam_engrave_feed, p.cam_engrave_plunge), (381.0, 254.0));
        assert_eq!((p.cam_drill_dwell, p.cam_rigid_tap, p.cam_heavy_bite, p.cam_bore_finish_turns, p.cam_spring_pass), (0.0, true, 0, 1, false));
    }

    /// A damaged or hand-edited file never hands a form a value the page refuses: it reads as the
    /// default, and the values it does accept are kept.
    #[test]
    fn values_outside_the_page_read_back_as_the_default() {
        let mut saved = serde_json::to_value(Prefs::default()).unwrap();
        saved["cam_clearance_above"] = serde_json::json!(-5.0);
        saved["cam_ramp_angle"] = serde_json::json!(0.0);
        saved["cam_heavy_bite"] = serde_json::json!(7);
        saved["cam_retract_above"] = serde_json::json!(2.0);
        let mut app = SolveApp::new(Default::default(), Default::default());
        app.load_prefs(&serde_json::json!({ "preferences": saved }).to_string());
        let p = &app.preferences;
        assert_eq!((p.cam_clearance_above, p.cam_ramp_angle, p.cam_heavy_bite), (0.4 * 25.4, 3.0, 0));
        assert_eq!(p.cam_retract_above, 2.0);
    }

    /// The control channel refuses a value the page would not take, and takes one it would.
    #[test]
    fn the_control_channel_refuses_values_the_page_would_not_take() {
        let mut app = SolveApp::new(Default::default(), Default::default());
        assert!(control(&mut app, &serde_json::json!({ "cam_ramp_angle": 0.0 })).is_err());
        assert!(control(&mut app, &serde_json::json!({ "cam_heavy_bite": 3 })).is_err());
        control(&mut app, &serde_json::json!({ "cam_ramp_angle": 5.0 })).unwrap();
        assert_eq!(app.preferences.cam_ramp_angle, 5.0);
    }

    /// Restore Defaults on the page puts the shop defaults back and keeps the library folders,
    /// which no page resets.
    #[test]
    fn restore_defaults_keeps_the_library_folders() {
        let mut app = SolveApp::new(Default::default(), Default::default());
        app.preferences.cam_tool_library = "K:/Tools".into();
        app.preferences.cam_clearance_above = 50.0;
        defaults(&mut app, PAGE_MANUFACTURE);
        assert_eq!(app.preferences.cam_clearance_above, 0.4 * 25.4);
        assert_eq!(app.preferences.cam_tool_library, "K:/Tools");
    }

    /// The page opens, shows its rows in the shop's unit and a typed inch value is kept in mm.
    #[test]
    fn the_page_shows_lengths_in_the_shops_unit() {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h.app.preferences.default_units = "in".into();
        open_at(&mut h.app, PAGE_MANUFACTURE);
        h.frames(4);
        for key in ["cam_clearance_above", "cam_tool_library", "cam_rigid_tap", "cam_heavy_bite", "cam_engrave_feed"] {
            assert!(crate::scenario::rect_of(&format!("prefs:{key}")).is_some(), "{key} is drawn");
        }
        assert!(h.widget("Clearance above the top").is_some());
    }
}
