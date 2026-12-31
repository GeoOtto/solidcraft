//! The quick way back for a toolpath form's box: pointed at, a box that holds something else than
//! its default has a small arrow at its right end that puts the default back, and a box of stock
//! to leave or finish passes a 0 beside it. One click, no menu.

use super::*;

/// What a pointed-at box goes back to, kept while the pointer stays in it: the shop's value takes
/// a whole new form to find.
#[derive(Clone, Debug)]
pub(super) struct Back {
    field: Field,
    tool: String,
    strategy: StrategyChoice,
    to: String,
}

/// The boxes 0 is an everyday answer in.
const ZERO: [Field; 8] =
    [F::WallStock, F::FloorStock, F::FinishPasses, F::BreakThrough, F::Dwell, F::BlendExtension, F::FixtureClearance, F::FixtureFloor];

/// The boxes worked out from the tool or the depth, which clearing puts back: no arrow of their own.
const WORKED_OUT: [Field; 6] = [F::Stepdown, F::Stepover, F::OptimalLoad, F::RoughPasses, F::BorePitch, F::LeadRadius];

/// What `field`'s box goes back to: the person's default if they have one, else what a cleared box
/// holds, the shop's or the one worked out.
pub(super) fn default_held(doc: &Document, form: &OperationForm, field: Field) -> Held {
    let own = usable(doc, &form.mine.saved, field, form.strategy).filter(|_| !field.every());
    own.and_then(|a| held(doc, form, field, &a)).unwrap_or_else(|| shop_or_own_height(doc, form, field))
}

/// 0 as `field`'s box writes it, where the box takes one.
pub(super) fn zero(doc: &Document, form: &OperationForm, field: Field) -> Option<Held> {
    let amount = typed(doc, field, "0").ok().filter(|_| ZERO.contains(&field))?;
    held(doc, form, field, &amount)
}

/// Whether two texts of a box say different values.
fn differ(doc: &Document, form: &OperationForm, field: Field, a: &str, b: &str) -> bool {
    if a.trim() == b.trim() {
        return false;
    }
    let number = |text: &str| match field.measure() {
        Measure::Length { .. } => read_length(doc, form, text),
        Measure::Angle(..) => length_input::eval(doc, text, ValueKind::Angle).ok().map(f64::to_degrees),
        _ => text.trim().trim_end_matches('%').trim().parse().ok(),
    };
    match (number(a), number(b)) {
        // Two lengths shown alike are alike.
        (Some(a), Some(b)) => (a - b).abs() > 1e-3,
        _ => true,
    }
}

/// The arrow and the 0 in `text_box` while it is pointed at; what was clicked.
pub(super) fn buttons(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm, field: Field, text_box: Option<egui::Rect>) -> Option<Ask> {
    if WORKED_OUT.contains(&field) {
        return None;
    }
    let here = |b: &egui::Rect| ui.is_enabled() && ui.rect_contains_pointer(*b);
    let (Some(text_box), Held::Text(now)) = (text_box.filter(here), field.get(form)) else {
        form.mine.back.take_if(|b| b.field == field);
        return None;
    };
    let kept = form.mine.back.take().filter(|b| b.field == field && b.tool == form.tool && b.strategy == form.strategy);
    let back = kept.or_else(|| match default_held(doc, form, field) {
        Held::Text(to) => Some(Back { field, tool: form.tool.clone(), strategy: form.strategy, to }),
        _ => None,
    })?;
    let to = Some(back.to.clone()).filter(|to| !to.trim().is_empty() && differ(doc, form, field, &now, to));
    let zero = match zero(doc, form, field) {
        // The arrow already says it where the default is 0.
        Some(Held::Text(zero)) if differ(doc, form, field, &now, &zero) && to.as_ref().is_none_or(|to| differ(doc, form, field, to, &zero)) => true,
        _ => false,
    };
    form.mine.back = Some(back);
    let t = solidcraft_theme::Tokens::get();
    let side = text_box.height() - t.space_4;
    let mut right = text_box.right() - t.space_2;
    let mut place = || {
        let at = egui::Rect::from_min_size(egui::pos2(right - side, text_box.center().y - side / 2.0), egui::Vec2::splat(side));
        right -= side;
        at
    };
    let mut asked = None;
    ui.push_id(("cam_box_back", field.word()), |ui| {
        if let Some(to) = &to {
            let at = place();
            // Over the unit, which stands at the box's right end.
            ui.painter().rect_filled(at, t.space_2, t.form_fill);
            let button = ui_kit::quiet_icon_button_at(ui, at, "restore", &tr!("ui.cam_box_back", value = to.trim()));
            crate::scenario::publish_target(&format!("cam:box-back:{}", field.word()), at);
            asked = button.clicked().then_some(Ask::Reset);
        }
        if zero {
            let at = place();
            let button = ui.interact(at, ui.scope_id().with("zero"), egui::Sense::click());
            let ink = if button.hovered() { t.form_primary } else { t.form_dim };
            ui.painter().rect_filled(at, t.space_2, t.form_fill);
            ui.painter().text(at.center(), egui::Align2::CENTER_CENTER, "0", egui::FontId::proportional(t.font_label), ink);
            crate::scenario::publish_target(&format!("cam:box-zero:{}", field.word()), at);
            if button.backing_on_hover_text(tr!("ui.cam_box_zero")).clicked() {
                asked = Some(Ask::Zero);
            }
        }
    });
    asked
}
