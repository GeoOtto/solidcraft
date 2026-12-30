//! Cutter comp in an operation form: a small button at the end of the Tool section's band, lit while
//! the control offsets the tool, that opens the list of choices.

use solidcraft_engine::doc::Document;

use crate::manufacture_operation_form::{OperationForm, StrategyChoice, compensation_names};
use crate::manufacture_rows as rows;
use crate::ui_kit;

/// The post that writes no cutter comp.
const NO_COMP_POST: &str = "mazak-smooth";

/// Whether the form's toolpath cuts beside a wall or could be thought to: drilling and probing do not.
pub(crate) fn has_button(form: &OperationForm) -> bool {
    form.kept_kind.is_none() && !form.strategy.is_probe() && form.strategy != StrategyChoice::Drill
}

/// Why the toolpath takes Computer only; nothing where there is a choice.
fn why_not(doc: &Document, form: &OperationForm) -> Option<&'static str> {
    use StrategyChoice as S;
    if form.strategy.compensations().len() < 2 {
        return Some(match form.strategy {
            s if s.is_3d() => tr!("ui.cam_op_comp_why_3d"),
            S::Adaptive => tr!("ui.cam_op_comp_why_rough"),
            S::Face => tr!("ui.cam_op_comp_why_face"),
            _ => tr!("ui.cam_op_comp_why_line"),
        });
    }
    let m = &doc.manufacture;
    let machine = m.setup(&form.setup).and_then(|s| s.machine.as_deref()).and_then(|id| m.machines.iter().find(|x| x.id == id));
    machine.is_some_and(|m| m.post == NO_COMP_POST).then(|| tr!("ui.cam_op_comp_why_mazak"))
}

/// The button in `band`, and what was picked from its list. Gray where the toolpath or the machine
/// has no choice, with why in its hover; one saved with comp there still opens, to be put back.
pub(crate) fn button(ui: &mut egui::Ui, doc: &Document, form: &mut OperationForm, band: egui::Rect) {
    let t = solidcraft_theme::Tokens::get();
    let names = compensation_names(form.strategy);
    if names.len() > 1 {
        form.compensation = form.compensation.min(names.len() - 1);
    }
    let on = if names.len() > 1 { form.compensation } else { 0 };
    let why = why_not(doc, form);
    let now = names.get(on).copied().unwrap_or_default();
    let name = tr!("ui.cam_op_compensation");
    let said = format!("{name}: {now}\n{}", why.unwrap_or(tr!("ui.cam_op_tip_compensation")));
    let at = rows::end_button(band);
    crate::scenario::publish_target("cam:op-comp", at);
    if why.is_some() && on == 0 {
        ui.push_id("cam_op_comp", |ui| {
            ui.disable();
            ui_kit::icon_button_colored(ui, at, "offset_symmetric", name, None)
        });
        let over = ui.interact(at, ui.scope_id().with("cam_op_comp_gray"), egui::Sense::hover());
        over.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, &said));
        over.on_hover_text(said);
        return;
    }
    if on != 0 {
        ui.painter().rect_filled(at, t.control_radius, t.selected_bg);
    }
    let ink = (on != 0).then_some(t.selected_ink);
    let button = ui.push_id("cam_op_comp", |ui| ui_kit::icon_button_colored(ui, at, "offset_symmetric", &said, ink)).inner;
    let items: Vec<ui_kit::Item> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let item =
                ui_kit::Item::action(&format!("cam_comp:{i}"), name, crate::manufacture_label_icons::for_label(name).unwrap_or("offset_symmetric"))
                    .checked(i == on);
            if i == 0 { item } else { item.off_because(why.map(str::to_string)) }
        })
        .collect();
    let picked = ui_kit::Menu::button_items(&button, &items).and_then(|item| item.id.strip_prefix("cam_comp:")?.parse().ok());
    if let Some(picked) = picked {
        form.compensation = picked;
    }
}
