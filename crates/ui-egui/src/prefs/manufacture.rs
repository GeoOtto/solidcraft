//! Manufacture preferences: the shop's starting values for new CAM operations (plan "Lean forms
//! and shop defaults", 2026-12-10). They live in one file for the whole shop,
//! `shop-defaults.json` beside the tool libraries (`cam.shop_defaults`), so every programming PC
//! starts new operations the same way. A new operation copies them when it is made; nothing
//! that cuts, posts or simulates reads them. Lengths show in the shop's unit (Design > units
//! for new designs) and are kept in mm.
use super::*;
use crate::length_input;
use crate::manufacture_my_defaults::{self as my_defaults, Amount, Group};
use solidcraft_cam_library::shop_defaults::{MAX_FIRST_OP, ShopDefaults};

/// The file as read and the values being edited.
#[derive(Default)]
pub(crate) struct ShopPage {
    /// The folder last read (`None`: not read yet).
    read_from: Option<String>,
    /// The values as saved (the built-ins with no file), and the copy being edited.
    saved: ShopDefaults,
    edit: ShopDefaults,
    /// The folder's tool libraries, for the drill cart to be picked from.
    libraries: Vec<String>,
    /// The file's hash as read, handed back on Save (`None`: no file yet).
    sha256: Option<String>,
    /// Whether a newer build wrote the file (Save is then off).
    newer: bool,
    /// The file's bad values, said as "field: why"; each reads as its built-in value.
    bad: Vec<String>,
    /// Why the file could not be read or saved.
    error: Option<String>,
    /// The tool library folder box had the keyboard last frame: the file is read once the typing
    /// ends (Enter or a click elsewhere), not on every key.
    typing: bool,
    mine: MinePage,
}

/// The My defaults list: the person's own starting values, which are preferences, not the shop's
/// file.
#[derive(Default)]
struct MinePage {
    /// The box being typed in: its key and text, until it is left.
    editing: Option<(String, String)>,
    /// Why the last typed value was not taken, under its row.
    refused: Option<(String, String)>,
    /// What Reset all took out, to put back while the window is open.
    taken: Option<my_defaults::Saved>,
    /// The shop's value of each row in words, worked out once for a unit.
    shop: std::collections::BTreeMap<(String, &'static str), String>,
}

/// The shop's length unit (Design > units for new designs) and mm in one of it. A unit this
/// page does not know shows in mm.
fn unit(app: &SolveApp) -> (&'static str, f64) {
    match app.preferences.default_units.as_str() {
        "in" => ("in", 25.4),
        "ft" => ("ft", 304.8),
        "cm" => ("cm", 10.0),
        "m" => ("m", 1000.0),
        _ => ("mm", 1.0),
    }
}

/// [`unit`]'s name as the language writes it.
fn unit_text(unit: &'static str) -> &'static str {
    match unit {
        "mm" => tr!("unit.mm.short"),
        "in" => tr!("unit.inch.short"),
        other => other,
    }
}

/// Read the file again when the folder changed since it was read.
fn refresh(app: &mut SolveApp) {
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let page = &app.prefs_window.cam_defaults;
    if page.typing || page.read_from.as_deref() == Some(folder.as_str()) {
        return;
    }
    let mut page = ShopPage { read_from: Some(folder.clone()), ..ShopPage::default() };
    if !folder.is_empty() {
        match app.session.execute("cam.shop_defaults", &serde_json::json!({ "folder": folder })) {
            Ok(answer) => match serde_json::from_value::<ShopDefaults>(answer["defaults"].clone()) {
                Ok(d) => {
                    page.saved = d.clone();
                    page.edit = d;
                    page.sha256 = answer["sha256"].as_str().map(str::to_string);
                    page.newer = answer["newer"] == true;
                    page.bad = answer["bad"]
                        .as_array()
                        .map(|b| b.iter().map(|x| format!("{}: {}", x["field"].as_str().unwrap_or("?"), x["why"].as_str().unwrap_or(""))).collect())
                        .unwrap_or_default();
                }
                Err(e) => page.error = Some(e.to_string()),
            },
            Err(e) => page.error = Some(e.to_string()),
        }
        page.libraries = app
            .session
            .execute("cam.tools.library", &serde_json::json!({ "folder": folder }))
            .ok()
            .and_then(|v| v["libraries"].as_array().map(|l| l.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()))
            .unwrap_or_default();
    }
    app.prefs_window.cam_defaults = page;
}

/// Restore Defaults: the built-in values, in the copy being edited (Save writes them), and the
/// built-in word for a toolpath and order of New Setup's sections.
pub(super) fn restore(app: &mut SolveApp) {
    app.prefs_window.cam_defaults.edit = ShopDefaults::default();
    app.preferences.cam_say_operation = Prefs::default().cam_say_operation;
    app.preferences.cam_setup_order = Prefs::default().cam_setup_order;
}

/// Write the edited values to the shop's file, then read it back.
fn save(app: &mut SolveApp) {
    let folder = app.preferences.cam_tool_library.trim().to_string();
    let page = &app.prefs_window.cam_defaults;
    let params = serde_json::json!({ "folder": folder, "defaults": page.edit, "base": page.sha256 });
    match app.session.execute("cam.shop_defaults.save", &params) {
        Ok(_) => {
            crate::manufacture_window::forget_shop_defaults();
            app.prefs_window.cam_defaults.read_from = None;
            refresh(app);
        }
        Err(e) => app.prefs_window.cam_defaults.error = Some(e.to_string()),
    }
}

/// The drill cart: none, or one of the folder's libraries. One the folder no longer lists stays in
/// the list, so a save never drops it unseen.
fn drill_cart_row(ui: &mut egui::Ui, app: &mut SolveApp) {
    let page = &app.prefs_window.cam_defaults;
    let mut names = page.libraries.clone();
    if !page.edit.drill_cart.is_empty() && !names.contains(&page.edit.drill_cart) {
        names.push(page.edit.drill_cart.clone());
    }
    let options: Vec<&str> = std::iter::once(tr!(app, "prefs.manufacture.drill_cart_none")).chain(names.iter().map(String::as_str)).collect();
    let mut picked = names.iter().position(|n| *n == page.edit.drill_cart).map_or(0, |i| i + 1);
    let response = ui_kit::choice_row(ui, tr!(app, "prefs.manufacture.drill_cart"), "prefs_cam_drill_cart", &mut picked, &options)
        .backing_on_hover_text(tr!(app, "prefs.manufacture.drill_cart_help"));
    crate::scenario::publish_target("prefs:cam_drill_cart", response.rect);
    app.prefs_window.cam_defaults.edit.drill_cart = picked.checked_sub(1).and_then(|i| names.get(i)).cloned().unwrap_or_default();
}

pub(super) fn show(app: &mut SolveApp, ui: &mut egui::Ui) {
    refresh(app);
    ui_kit::settings_page(ui, |ui| {
        let t = Tokens::get();
        let labels = t.space_24 * 8.0;
        ui_kit::settings_heading(ui, tr!(app, "prefs.structure.manufacture"), tr!(app, "prefs.manufacture.note"));
        ui_kit::settings_section(ui, "cam_libraries", tr!(app, "prefs.manufacture.libraries"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                folder_row(ui, app, "prefs.manufacture.tool_library", "cam_tool_library", |p| &mut p.cam_tool_library);
                folder_row(ui, app, "prefs.manufacture.fixture_library", "cam_fixture_library", |p| &mut p.cam_fixture_library);
                folder_row(ui, app, "prefs.manufacture.machine_library", "cam_machine_library", |p| &mut p.cam_machine_library);
                folder_row(ui, app, "prefs.manufacture.customers_folder", "cam_customers_folder", |p| &mut p.cam_customers_folder);
                let tip = help(app, "prefs.manufacture.shop_site");
                ui_kit::settings_row_help(ui, tr!(app, "prefs.manufacture.shop_site"), &tip, |ui| {
                    let hint = tr!(app, "prefs.manufacture.shop_site_none").to_string();
                    let (_, response) = ui_kit::text_field_reserving(ui, &mut app.preferences.cam_shop_site, &hint, 0.0);
                    crate::scenario::publish_target("prefs:cam_shop_site", response.rect);
                });
            });
        });
        ui_kit::settings_section(ui, "cam_words", tr!(app, "prefs.manufacture.words"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| {
                let words = [tr!(app, "prefs.manufacture.toolpath_word_toolpath"), tr!(app, "prefs.manufacture.toolpath_word_operation")];
                let mut word = usize::from(app.preferences.cam_say_operation);
                let response = ui_kit::choice_row(ui, tr!(app, "prefs.manufacture.toolpath_word"), "prefs_cam_say_operation", &mut word, &words)
                    .backing_on_hover_text(tr!(app, "prefs.manufacture.toolpath_word_help"));
                app.preferences.cam_say_operation = word == 1;
                crate::scenario::publish_target("prefs:cam_say_operation", response.rect);
            });
        });
        ui_kit::settings_section(ui, "cam_setup_order", tr!(app, "prefs.manufacture.setup_order"), |ui| {
            ui_kit::settings_form(ui, labels, |ui| crate::manufacture_setup_order::preference(app, ui));
        });
        ui_kit::settings_section(ui, "cam_simulate", tr!(app, "prefs.manufacture.simulate"), |ui| {
            let every = setting::cam_check_every_operation(app, ui);
            crate::scenario::publish_target("prefs:cam_check_every_operation", every.rect);
        });
        let (shop_unit, _) = unit(app);
        ui_kit::with_label_icons(ui, crate::manufacture_label_icons::for_label, |ui| {
            ui_kit::settings_section(ui, "cam_mine", tr!(app, "prefs.manufacture.mine"), |ui| {
                length_input::with_unit(shop_unit, || mine_list(ui, app, labels, shop_unit));
            });
        });
        let folder = app.preferences.cam_tool_library.trim().is_empty();
        let mut notes: Vec<String> = Vec::new();
        if folder {
            notes.push(tr!(app, "prefs.manufacture.no_folder").to_string());
        }
        if let Some(e) = &app.prefs_window.cam_defaults.error {
            notes.push(e.clone());
        }
        if app.prefs_window.cam_defaults.newer {
            notes.push(tr!(app, "prefs.manufacture.newer").to_string());
        }
        for b in &app.prefs_window.cam_defaults.bad {
            notes.push(tr!(app, "prefs.manufacture.bad_value", what = b).to_string());
        }
        let page = &app.prefs_window.cam_defaults;
        if page.typing && page.edit != page.saved {
            notes.push(tr!(app, "prefs.manufacture.unsaved_folder").to_string());
        }
        for note in &notes {
            ui_kit::settings_inline_note(ui, note);
        }
        // After a refusal (another PC saved meanwhile) the file is read again on a press; edits
        // not saved are dropped then.
        if app.prefs_window.cam_defaults.error.is_some() && !folder {
            let again = ui_kit::button(ui, tr!(app, "prefs.manufacture.read_again"), ui_kit::Button::Normal);
            crate::scenario::publish_target("prefs:cam_defaults_read_again", again.rect);
            if again.clicked() {
                app.prefs_window.cam_defaults.read_from = None;
                refresh(app);
            }
        }
        let read_only = folder || app.prefs_window.cam_defaults.newer;
        ui.add_enabled_ui(!read_only, |ui| {
            ui_kit::settings_section(ui, "cam_heights", tr!(app, "prefs.manufacture.heights"), |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    length_row(ui, app, "prefs.manufacture.clearance_above", "cam_clearance_above", |d| &mut d.clearance_above);
                    length_row(ui, app, "prefs.manufacture.retract_above", "cam_retract_above", |d| &mut d.retract_above);
                    percent_row(ui, app, "prefs.manufacture.lead_share", "cam_lead_share", |d| &mut d.lead_radius_of_diameter, 5.0..=100.0);
                    number_row(ui, app, "prefs.manufacture.ramp_angle", "cam_ramp_angle", |d| &mut d.ramp_angle, ("deg", 0.1..=90.0));
                });
            });
            ui_kit::settings_section(ui, "cam_2d", tr!(app, "prefs.manufacture.cutting"), |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    length_row(ui, app, "prefs.manufacture.finish_stepover", "cam_finish_stepover", |d| &mut d.finish_stepover);
                    feed_row(ui, app, "prefs.manufacture.free_feed", "cam_free_feed", |d| &mut d.free_feed);
                    length_row(ui, app, "prefs.manufacture.chamfer_tip_offset", "cam_chamfer_tip_offset", |d| &mut d.chamfer_tip_offset);
                    drill_cart_row(ui, app);
                    length_row(ui, app, "prefs.manufacture.drill_feed_above", "cam_drill_feed_above", |d| &mut d.drill_feed_above);
                    number_row(ui, app, "prefs.manufacture.drill_dwell", "cam_drill_dwell", |d| &mut d.drill_dwell, ("s", 0.0..=60.0));
                    let options = [tr!(app, "prefs.manufacture.heavy_bite_slow"), tr!(app, "prefs.manufacture.heavy_bite_even")];
                    let mut bite = usize::from(app.prefs_window.cam_defaults.edit.heavy_bite.min(1));
                    let response = ui_kit::choice_row(ui, tr!(app, "prefs.manufacture.heavy_bite"), "prefs_cam_heavy_bite", &mut bite, &options)
                        .backing_on_hover_text(tr!(app, "prefs.manufacture.heavy_bite_help"));
                    app.prefs_window.cam_defaults.edit.heavy_bite = u8::from(bite == 1);
                    crate::scenario::publish_target("prefs:cam_heavy_bite", response.rect);
                    ui_kit::settings_row_help(
                        ui,
                        tr!(app, "prefs.manufacture.bore_finish_turns"),
                        tr!(app, "prefs.manufacture.bore_finish_turns_help"),
                        |ui| {
                            let response = ui_kit::settings_whole_number(ui, &mut app.prefs_window.cam_defaults.edit.bore_finish_turns, 1..=20);
                            crate::scenario::publish_target("prefs:cam_bore_finish_turns", response.rect);
                        },
                    );
                    ui_kit::settings_row_help(
                        ui,
                        tr!(app, "prefs.manufacture.thread_radial_passes"),
                        tr!(app, "prefs.manufacture.thread_radial_passes_help"),
                        |ui| {
                            let response = ui_kit::settings_whole_number(ui, &mut app.prefs_window.cam_defaults.edit.thread_radial_passes, 1..=20);
                            crate::scenario::publish_target("prefs:cam_thread_radial_passes", response.rect);
                        },
                    );
                });
                check_row(ui, app, "prefs.manufacture.rigid_tap", "cam_rigid_tap", |d| &mut d.rigid_tap);
                check_row(ui, app, "prefs.manufacture.spring_pass", "cam_spring_pass", |d| &mut d.spring_pass);
            });
            ui_kit::settings_section(ui, "cam_3d", tr!(app, "prefs.manufacture.surfaces"), |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    number_row(ui, app, "prefs.manufacture.steep_angle", "cam_steep_angle", |d| &mut d.steep_angle, ("deg", 1.0..=89.0));
                    length_row_by(ui, app, "prefs.manufacture.rough_tolerance", "cam_rough_tolerance", |d| &mut d.rough_tolerance, 0.001);
                    length_row_by(ui, app, "prefs.manufacture.finish_tolerance", "cam_finish_tolerance", |d| &mut d.finish_tolerance, 0.0001);
                });
            });
            ui_kit::settings_section(ui, "cam_probe_engrave", tr!(app, "prefs.manufacture.probing_engraving"), |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    length_row(ui, app, "prefs.manufacture.probe_clearance", "cam_probe_clearance", |d| &mut d.probe_clearance);
                    length_row(ui, app, "prefs.manufacture.engrave_height", "cam_engrave_height", |d| &mut d.engrave_height);
                    length_row(ui, app, "prefs.manufacture.engrave_depth", "cam_engrave_depth", |d| &mut d.engrave_depth);
                    length_row(ui, app, "prefs.manufacture.engrave_clearance", "cam_engrave_clearance", |d| &mut d.engrave_clearance);
                    feed_row(ui, app, "prefs.manufacture.engrave_feed", "cam_engrave_feed", |d| &mut d.engrave_feed);
                    feed_row(ui, app, "prefs.manufacture.engrave_plunge", "cam_engrave_plunge", |d| &mut d.engrave_plunge);
                });
            });
            ui_kit::settings_section(ui, "cam_stock", tr!(app, "prefs.manufacture.stock"), |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    ui_kit::settings_row_help(ui, tr!(app, "prefs.manufacture.first_op"), tr!(app, "prefs.manufacture.first_op_help"), |ui| {
                        let response = ui_kit::settings_whole_number(ui, &mut app.prefs_window.cam_defaults.edit.first_op, 1..=MAX_FIRST_OP);
                        crate::scenario::publish_target("prefs:cam_first_op", response.rect);
                    });
                    length_row(ui, app, "prefs.manufacture.stock_round_to", "cam_stock_round_to", |d| &mut d.stock_round_to);
                    length_row(ui, app, "prefs.manufacture.tenon_height", "cam_tenon_height", |d| &mut d.tenon_height);
                    length_row(ui, app, "prefs.manufacture.parallels_height", "cam_parallels_height", |d| &mut d.parallels_height);
                });
            });
            let page = &app.prefs_window.cam_defaults;
            let problems = page.edit.problems();
            if let Some(p) = problems.first() {
                ui_kit::settings_inline_note(ui, &tr!(app, "prefs.manufacture.cannot_save", what = &format!("{}: {}", p.field, p.why)));
            }
            let changed = page.edit != page.saved;
            let saving = ui
                .add_enabled_ui(changed && problems.is_empty(), |ui| ui_kit::button(ui, tr!(app, "prefs.manufacture.save"), ui_kit::Button::Normal))
                .inner;
            crate::scenario::publish_target("prefs:cam_defaults_save", saving.rect);
            if saving.clicked() {
                save(app);
            }
        });
    });
}

/// The person's own starting values, by toolpath type, each with the shop's beside it and a way
/// back to it.
fn mine_list(ui: &mut egui::Ui, app: &mut SolveApp, labels: f32, shop_unit: &'static str) {
    ui_kit::settings_inline_note(ui, tr!(app, "prefs.manufacture.mine_note"));
    let groups = my_defaults::listed(&app.session.doc, &app.preferences.cam_my_defaults);
    if groups.is_empty() {
        ui_kit::settings_inline_note(ui, tr!(app, "prefs.manufacture.mine_none"));
    }
    for (group, rows) in &groups {
        let title = match group {
            Group::Type(s) => s.label(),
            Group::Every => tr!(app, "prefs.manufacture.mine_every"),
            Group::Setup => tr!(app, "prefs.manufacture.mine_setup"),
        };
        ui_kit::section_heading(ui, title);
        ui_kit::settings_form(ui, labels, |ui| {
            for (field, key) in rows {
                ui.push_id(key, |ui| mine_row(ui, app, *group, *field, key, shop_unit));
            }
        });
    }
    let page = &mut app.prefs_window.cam_defaults.mine;
    if !groups.is_empty() {
        let all = ui_kit::icon_label_button(ui, tr!("prefs.manufacture.mine_reset_all"), "restore", true, false)
            .backing_on_hover_text(tr!("prefs.manufacture.mine_reset_all_help"));
        crate::scenario::publish_target("prefs:cam_mine_reset_all", all.rect);
        if all.clicked() {
            page.taken = Some(std::mem::take(&mut app.preferences.cam_my_defaults));
            page.editing = None;
            page.refused = None;
        }
    } else if page.taken.is_some() {
        let back = ui_kit::icon_label_button(ui, tr!("prefs.manufacture.mine_put_back"), "undo", true, false);
        crate::scenario::publish_target("prefs:cam_mine_put_back", back.rect);
        if back.clicked()
            && let Some(taken) = page.taken.take()
        {
            app.preferences.cam_my_defaults = taken;
        }
    }
}

/// One of the person's defaults: its value to change, the shop's, and Reset.
fn mine_row(ui: &mut egui::Ui, app: &mut SolveApp, group: Group, field: my_defaults::Field, key: &str, shop_unit: &'static str) {
    let Some(amount) = app.preferences.cam_my_defaults.get(key).cloned() else { return };
    let at = (key.to_string(), shop_unit);
    if !app.prefs_window.cam_defaults.mine.shop.contains_key(&at) {
        let shop = crate::manufacture_window::shop_defaults(app);
        let words = my_defaults::shop_words(&app.session.doc, group, field, shop.as_ref());
        app.prefs_window.cam_defaults.mine.shop.insert(at.clone(), words);
    }
    let shop = app.prefs_window.cam_defaults.mine.shop.get(&at).cloned().unwrap_or_default();
    let mut now = None;
    let mut reset = false;
    ui_kit::settings_row_help(ui, field.label(), tr!("prefs.manufacture.mine_row_help"), |ui| {
        let width = Tokens::get().space_24 * 7.0;
        let value = match my_defaults::tick_or_list(field) {
            (true, _) => {
                let mut on = amount == Amount::On(true);
                let response = ui_kit::checkbox(ui, "", &mut on);
                if on != (amount == Amount::On(true)) {
                    now = Some(Amount::On(on));
                }
                response
            }
            (_, true) => {
                let was = my_defaults::choice_at(field, &amount);
                let mut at = was;
                let response = ui
                    .scope(|ui| {
                        ui.set_max_width(width);
                        ui_kit::dropdown(ui, &format!("prefs_cam_mine_{key}"), &mut at, &field.choices())
                    })
                    .inner;
                if at != was {
                    now = my_defaults::choice_of(field, at);
                }
                response
            }
            _ => {
                let page = &mut app.prefs_window.cam_defaults.mine;
                let mut text = match &page.editing {
                    Some((k, text)) if k == key => text.clone(),
                    _ => my_defaults::words(&app.session.doc, field, &amount),
                };
                let (_, response) = ui
                    .scope(|ui| {
                        ui.set_max_width(width);
                        ui_kit::text_field_reserving(ui, &mut text, "", 0.0)
                    })
                    .inner;
                if response.has_focus() {
                    page.editing = Some((key.to_string(), text));
                } else if page.editing.as_ref().is_some_and(|(k, _)| k == key) {
                    // Left (Enter or a click elsewhere): taken when it changed and reads.
                    page.editing = None;
                    page.refused = None;
                    if text != my_defaults::words(&app.session.doc, field, &amount) {
                        match my_defaults::typed(&app.session.doc, field, &text) {
                            Ok(typed) => now = Some(typed),
                            Err(why) => page.refused = Some((key.to_string(), why)),
                        }
                    }
                }
                response
            }
        };
        crate::scenario::publish_target(&format!("prefs:cam_mine:{key}"), value.rect);
        // Reset keeps its place at the right; a long shop's value is cut short between the two.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = ui_kit::icon_label_button(ui, tr!("prefs.manufacture.mine_reset"), "restore", true, false)
                .backing_on_hover_text(tr!("prefs.manufacture.mine_reset_help"));
            crate::scenario::publish_target(&format!("prefs:cam_mine_reset:{key}"), button.rect);
            reset = button.clicked();
            if !shop.is_empty() {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    ui_kit::text(ui, &tr!("prefs.manufacture.mine_shop", value = &shop), ui_kit::Text::Inline);
                });
            }
        });
    });
    if let Some((_, why)) = app.prefs_window.cam_defaults.mine.refused.as_ref().filter(|(k, _)| k == key) {
        ui_kit::settings_inline_note(ui, why);
    }
    if reset {
        app.preferences.cam_my_defaults.remove(key);
    } else if let Some(now) = now {
        app.preferences.cam_my_defaults.insert(key.to_string(), now);
    }
}

/// The help text of a row: its id with `_help`.
fn help(app: &SolveApp, label: &str) -> String {
    app.tr_by_id(&format!("{label}_help")).to_string()
}

/// A folder path, typed (the forms' Choose buttons set it too).
fn folder_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut Prefs) -> &mut String) {
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    ui_kit::settings_row_help(ui, &text, &tip, |ui| {
        // With no folder of its own the fixture library can be the shop's: that one is shown.
        let shop = if key == "cam_fixture_library" { crate::manufacture_fixture_view::folder_of(&app.preferences, false) } else { String::new() };
        let hint = if shop.is_empty() { app.tr_by_id("prefs.manufacture.folder_none").to_string() } else { shop };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if app.services.pick_folder.is_some() {
                let browse = ui_kit::button(ui, tr!(app, "prefs.folder_browse").to_string(), ui_kit::Button::Normal);
                crate::scenario::publish_target(&format!("prefs:{key}:browse"), browse.rect);
                if browse.clicked() {
                    let current = field(&mut app.preferences).clone();
                    app.pick_folder(&current, move |app, path| {
                        if let Some(path) = path {
                            *field(&mut app.preferences) = path;
                        }
                    });
                }
            }
            let (_, response) = ui_kit::text_field_reserving(ui, field(&mut app.preferences), &hint, 0.0);
            crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
            // Only the tool library folder holds the shop defaults file.
            if key == "cam_tool_library" {
                app.prefs_window.cam_defaults.typing = response.has_focus();
            }
        });
    });
}

/// A length kept in mm, shown and typed in the shop's unit.
fn length_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut ShopDefaults) -> &mut f64) {
    length_row_by(ui, app, label, key, field, 0.1);
}

/// [`length_row`] whose drag moves about `step` mm a step: a tolerance's 0.0004 in needs finer
/// steps, and the box shows as many places as its step has.
fn length_row_by(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut ShopDefaults) -> &mut f64, step: f64) {
    let (suffix, k) = unit(app);
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    ui_kit::settings_row_help(ui, &text, &tip, |ui| {
        let mut shown = *field(&mut app.prefs_window.cam_defaults.edit) / k;
        // A drag moves about `step` mm a step in any unit.
        let speed = step / k;
        let response = ui_kit::settings_number(ui, &mut shown, 0.0..=254.0 / k, speed);
        if response.changed() && shown.is_finite() {
            *field(&mut app.prefs_window.cam_defaults.edit) = shown * k;
        }
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, unit_text(suffix), ui_kit::Text::Inline);
    });
}

/// A feed kept in mm/min, shown in in/min or mm/min.
fn feed_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut ShopDefaults) -> &mut f64) {
    let (unit_name, k) = unit(app);
    let suffix = format!("{unit_name}/min");
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    ui_kit::settings_row_help(ui, &text, &tip, |ui| {
        let mut shown = *field(&mut app.prefs_window.cam_defaults.edit) / k;
        let response = ui_kit::settings_number(ui, &mut shown, 0.0..=100_000.0 / k, 0.1);
        if response.changed() && shown.is_finite() {
            *field(&mut app.prefs_window.cam_defaults.edit) = shown * k;
        }
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, &suffix, ui_kit::Text::Inline);
    });
}

/// A share shown as a percent: `range` in percent, the value kept as a fraction.
fn percent_row(
    ui: &mut egui::Ui,
    app: &mut SolveApp,
    label: &str,
    key: &str,
    field: fn(&mut ShopDefaults) -> &mut f64,
    range: std::ops::RangeInclusive<f64>,
) {
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    ui_kit::settings_row_help(ui, &text, &tip, |ui| {
        let mut shown = *field(&mut app.prefs_window.cam_defaults.edit) * 100.0;
        let response = ui_kit::settings_number(ui, &mut shown, range, 0.5);
        if response.changed() && shown.is_finite() {
            *field(&mut app.prefs_window.cam_defaults.edit) = shown / 100.0;
        }
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, "%", ui_kit::Text::Inline);
    });
}

/// A plain number with its unit (degrees, seconds) and the range the shop file allows.
fn number_row(
    ui: &mut egui::Ui,
    app: &mut SolveApp,
    label: &str,
    key: &str,
    field: fn(&mut ShopDefaults) -> &mut f64,
    (suffix, range): (&str, std::ops::RangeInclusive<f64>),
) {
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    ui_kit::settings_row_help(ui, &text, &tip, |ui| {
        let response = ui_kit::settings_number(ui, field(&mut app.prefs_window.cam_defaults.edit), range, 0.1);
        crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
        ui_kit::text(ui, suffix, ui_kit::Text::Inline);
    });
}

/// A tick box with its hover help.
fn check_row(ui: &mut egui::Ui, app: &mut SolveApp, label: &str, key: &str, field: fn(&mut ShopDefaults) -> &mut bool) {
    let tip = help(app, label);
    let text = app.tr_by_id(label).to_string();
    let response = ui_kit::checkbox(ui, &text, field(&mut app.prefs_window.cam_defaults.edit)).backing_on_hover_text(tip);
    crate::scenario::publish_target(&format!("prefs:{key}"), response.rect);
}

#[cfg(test)]
#[path = "manufacture_tests.rs"]
mod tests;
