//! Extra entries in the right-click menu of one form row (a value's "Make this my default").
//!
//! A text box has its own right-click menu ([`super::text_menu`]); within [`with_row_menu`] the
//! row's entries come first in it. Anywhere else on the row (its label, a tick box, a list) a
//! right-click opens the row's entries alone.

use egui::{Id, Rect, Sense, Ui};

use super::{Item, Menu};

/// The stack tag a text box in the row finds the entries by.
const TAG: &str = "sc_row_menu";
/// Where the row's text box was drawn, and the entry picked in its menu.
const BOX: &str = "sc_row_menu_box";
const PICKED: &str = "sc_row_menu_picked";
/// When the touch began that last opened a row's menu.
const TOUCHED: &str = "sc_row_menu_touched";

/// What the tag holds.
#[derive(Clone)]
pub(crate) struct RowEntries {
    id: Id,
    pub(crate) items: Vec<Item>,
}

impl RowEntries {
    /// The row's entries, when `ui` is in one.
    pub(crate) fn of(ui: &Ui) -> Option<&RowEntries> {
        ui.stack().iter().find_map(|node| node.tags().get_downcast::<RowEntries>(TAG))
    }

    /// The row's text box is drawn at `rect`: its own menu opens there.
    pub(crate) fn note_box(&self, ctx: &egui::Context, rect: Rect) {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(self.id.with(BOX), (pass, rect)));
    }

    /// `item` was picked in the text box's menu.
    pub(crate) fn note_picked(&self, ctx: &egui::Context, item: Item) {
        ctx.data_mut(|d| d.insert_temp(self.id.with(PICKED), item));
    }
}

/// What a row drawn by [`with_row_menu`] gave back.
pub struct RowMenu<R> {
    pub inner: R,
    /// The row's entry picked this frame.
    pub picked: Option<Item>,
    /// The whole row.
    pub rect: Rect,
    /// The row's text box, when it has one.
    pub text_box: Option<Rect>,
}

/// Where a finger has been held still for as long as a menu asks: the touch screen's right-click.
/// Answers on every frame until the finger lifts or moves away.
fn held_touch(ctx: &egui::Context) -> Option<egui::Pos2> {
    let options = ctx.options(|o| o.input_options);
    ctx.input(|i| {
        let held = i.any_touches() && i.pointer.primary_down() && i.time - i.pointer.press_start_time()? > options.max_click_duration;
        let from = i.pointer.press_origin()?;
        (held && from.distance(i.pointer.latest_pos()?) <= options.max_click_dist).then_some(from)
    })
}

/// Whether the touch under way has opened a row's menu: it opens no second one, and it drags no
/// number until it lifts.
pub(crate) fn touch_opened_menu(ctx: &egui::Context) -> bool {
    let began = ctx.input(|i| i.pointer.press_start_time());
    began.is_some() && ctx.data(|d| d.get_temp::<Option<f64>>(Id::unique(TOUCHED))).flatten() == began
}

/// Whether a row's entries are needed this frame: a right-click or a held touch is under way, or a menu is open.
/// Rows whose entries take work to make pass none otherwise. The other buttons ask for none: the
/// view is turned and moved with them held, a frame at a time.
pub fn row_menu_wanted(ctx: &egui::Context) -> bool {
    Menu::any_open(ctx)
        || held_touch(ctx).is_some()
        || ctx.input(|i| {
            let right = egui::PointerButton::Secondary;
            i.pointer.button_down(right) || i.pointer.button_pressed(right) || i.pointer.button_released(right) || i.key_pressed(egui::Key::F10)
        })
}

/// Draw a row whose right-click menu starts with `items`. `id` names the row and must stay the
/// same from frame to frame. Tokens: `none`.
pub fn with_row_menu<R>(ui: &mut Ui, id: Id, items: Vec<Item>, add: impl FnOnce(&mut Ui) -> R) -> RowMenu<R> {
    let ctx = ui.ctx().clone();
    let tag = RowEntries { id, items: items.clone() };
    let drawn = ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag_value(TAG, tag)), add);
    let rect = drawn.response.rect;
    let pass = ctx.cumulative_pass_nr();
    let text_box = ctx.data(|d| d.get_temp::<(u64, Rect)>(id.with(BOX))).filter(|(at, _)| *at == pass).map(|(_, r)| r);
    let mut picked = ctx.data_mut(|d| d.remove_temp::<Item>(id.with(PICKED)));
    // Sensed with no entries too: a press is judged by what was under the pointer the frame before.
    let row = ui.interact(rect, id.with("row"), Sense::hover());
    if !items.is_empty() && ui.is_enabled() {
        let in_box = text_box.is_some_and(|b| ctx.pointer_interact_pos().is_some_and(|p| b.contains(p)));
        if Menu::response_is_open(&row) || (!in_box && Menu::context_active(&row)) {
            picked = picked.or(Menu::context_items(&row, &items));
        } else if let Some(at) = held_touch(&ctx)
            && !in_box
            && rect.contains(at)
            && ctx.layer_id_at(at) == Some(row.layer_id)
            && !touch_opened_menu(&ctx)
        {
            let began = ctx.input(|i| i.pointer.press_start_time());
            ctx.data_mut(|d| d.insert_temp(Id::unique(TOUCHED), began));
            picked = picked.or(Menu::button_items_triggered(&row, &items, true).picked);
        }
    }
    RowMenu { inner: drawn.inner, picked, rect, text_box }
}
