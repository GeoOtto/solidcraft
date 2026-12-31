//! The lines the toolpath forms are built of: one picked thing on a line of its own, with its
//! number, what it is and a choice of its own.

use egui::{Color32, FontId, Rect, Sense, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::ui_kit::{self, BackingTooltipExt as _};

/// Height of a count.
const PILL: f32 = 17.0;

/// Fills a row from edge to edge of the panel; the picked one with a bar at its start.
pub(crate) fn fill(ui: &egui::Ui, row: Rect, colour: Color32, picked: bool) {
    let full = Rect::from_x_y_ranges(ui.clip_rect().x_range(), row.y_range());
    ui.painter().rect_filled(full, 0.0, colour);
    if picked {
        let t = Tokens::get();
        ui.painter().rect_filled(Rect::from_min_size(full.min, vec2(3.0, full.height())), 0.0, t.form_primary);
    }
}

/// `text` on one line of at most `width`, cut short with an ellipsis.
pub(crate) fn words(ui: &egui::Ui, text: &str, font: FontId, ink: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// A count on a round spot of `colour` (red for problems), its right edge in the middle of `right`;
/// the place it takes.
pub(crate) fn pill(ui: &egui::Ui, right: egui::Pos2, count: usize, colour: Color32) -> Rect {
    let t = Tokens::get();
    let text = count.to_string();
    let words = ui.painter().layout_no_wrap(text.clone(), ui_kit::type_face::semibold(t.font_small), t.panel);
    let wide = (words.size().x + 2.0 * t.space_4).max(PILL + 1.0);
    pill_of(ui, right - vec2(wide, 0.0), &text, colour, t.panel)
}

/// `text` on a round spot of `colour`, its left edge in the middle of `left`; the place it takes.
fn pill_of(ui: &egui::Ui, left: egui::Pos2, text: &str, colour: Color32, ink: Color32) -> Rect {
    let t = Tokens::get();
    let words = ui.painter().layout_no_wrap(text.to_owned(), ui_kit::type_face::semibold(t.font_small), ink);
    let size = vec2((words.size().x + 2.0 * t.space_4).max(PILL + 1.0), PILL);
    let at = Rect::from_min_size(pos2(left.x, left.y - size.y / 2.0), size);
    ui.painter().rect_filled(at, PILL / 2.0, colour);
    ui.painter().galley(at.center() - words.size() / 2.0, words, ink);
    at
}

/// One picked thing on a line of its own: its words, and an x at the end that takes it off.
pub(crate) struct Picked {
    pub removed: bool,
    pub pointed: bool,
    /// Its choice was pressed, also on what it was on.
    pub chosen: bool,
}

/// Draws one [`Picked`] line; lit while the pointer is on it, as the thing is on the part.
pub(crate) fn picked(ui: &mut egui::Ui, label: &str, remove: &str) -> Picked {
    picked_with(ui, None, false, label, label, remove, None)
}

/// [`picked`] with its number on a round spot in front, lit too while the pointer is on the thing
/// itself (`lit`), with `said` as its hover and, before the x, a
/// choice of its own: its options and the one on, which a press changes.
pub(crate) fn picked_with(
    ui: &mut egui::Ui,
    number: Option<usize>,
    lit: bool,
    label: &str,
    said: &str,
    remove: &str,
    choice: Option<(&[&str], &mut usize)>,
) -> Picked {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui_kit::row_height()), Sense::hover());
    let row = ui.interact(rect, ui.scope_id().with(("cam_picked", number, label)), Sense::hover());
    let pointed = lit || ui.rect_contains_pointer(rect);
    if pointed {
        fill(ui, rect, t.selected_bg, true);
    }
    let side = rect.height().min(rect.width());
    let end = Rect::from_min_size(pos2(rect.right() - side, rect.top()), vec2(side, side));
    let ink = if pointed { t.selected_ink } else { t.form_ink };
    let mut left = rect.left() + t.space_4;
    if let Some(number) = number {
        let spot = pill_of(ui, pos2(left, rect.center().y), &number.to_string(), t.control_fill, ink);
        left = spot.right() + t.space_8;
    }
    let mut chosen = false;
    // Its choice takes half the line at most, so the words before it stay readable.
    let wide = if choice.is_some() { ((end.left() - left) * 0.68).min(ui_kit::row_height() * 7.0) } else { 0.0 };
    let line = words(ui, label, FontId::proportional(t.font_label), ink, end.left() - left - wide - t.space_4);
    ui.painter().galley(pos2(left, rect.center().y - line.size().y / 2.0), line, ink);
    if let Some((options, on)) = choice {
        let at = Rect::from_min_max(pos2(end.left() - wide, rect.top()), pos2(end.left(), rect.bottom()));
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(("cam_picked_choice", number, label)).max_rect(at));
        chosen = ui_kit::segmented(&mut ui, on, options, ui_kit::Segments::default());
    }
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, said));
    if said != label {
        row.backing_on_hover_text(said);
    }
    // Children beside the line, not under it: they take no room of their own below it.
    let mut x = ui.new_child(egui::UiBuilder::new().id_salt(("cam_picked_x", number, label)).max_rect(end));
    let bin = ui_kit::icon_button_colored(&mut x, end, "close", remove, None);
    Picked { removed: bin.clicked(), pointed, chosen }
}
