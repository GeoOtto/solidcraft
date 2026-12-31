//! The one-page Manufacture forms' shared pieces (George, 2026-12-23, "everything on one page"):
//! the head, section headings, picture buttons, boxes side by side, boxes beside the picture they
//! size, and the closed More fold's line. They take plain words, pictures and values, so the
//! operation form and the setup form look and work alike; what a box means stays in its form.

use egui::{FontId, Rect, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// Narrowest a picture button gets, points.
const TILE: f32 = 70.0;

/// What a picture button shows: an icon by name, or a small drawing of its own.
#[derive(Clone, Copy)]
pub(crate) enum Art<'a> {
    Icon(&'a str),
    Drawn(fn(&egui::Painter, Rect)),
}

/// A picture button: its picture over its name.
pub(crate) struct Tile<'a> {
    pub art: Art<'a>,
    pub label: &'a str,
    /// Said on hover.
    pub about: &'a str,
    pub on: bool,
    /// Its name for the control channel, as `cam:op-type:cam_face`.
    pub target: String,
}

/// Picture buttons in a grid of up to `most` across; the place of the one pressed.
pub(crate) fn tiles(ui: &mut egui::Ui, id: impl egui::AsIdSalt, most: usize, list: &[Tile<'_>]) -> Option<usize> {
    let gap = ui.spacing().item_spacing.x;
    let across = (((ui.available_width() + gap) / (TILE + gap)).floor() as usize).clamp(2, most.max(2));
    let mut pressed = None;
    ui.push_id(id, |ui| {
        for (n, line) in list.chunks(across).enumerate() {
            ui.push_id(n, |ui| {
                ui.columns(across, |cells| {
                    for (i, (cell, shown)) in cells.iter_mut().zip(line).enumerate() {
                        if tile(cell, shown, false, true) {
                            pressed = Some(n * across + i);
                        }
                    }
                });
            });
        }
    });
    pressed
}

/// Small picture buttons, `across` on each line however narrow the form is; the place of the one
/// pressed. The ones at the places in `off` are gray: they can't be pressed, and their hover says why.
pub(crate) fn tile_lines(ui: &mut egui::Ui, id: impl egui::AsIdSalt, across: usize, list: &[Tile<'_>], off: &[usize]) -> Option<usize> {
    let mut pressed = None;
    ui.push_id(id, |ui| {
        let gap = Tokens::get().space_4;
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (n, line) in list.chunks(across.max(1)).enumerate() {
            ui.push_id(n, |ui| {
                ui.columns(across.max(1), |cells| {
                    for (i, (cell, shown)) in cells.iter_mut().zip(line).enumerate() {
                        let place = n * across + i;
                        if tile(cell, shown, true, !off.contains(&place)) {
                            pressed = Some(place);
                        }
                    }
                });
            });
        }
    });
    pressed
}

/// Picture buttons all on one line, smaller, however many there are (George, 2026-12-26: "the stock
/// selections being in one line"); the place of the one pressed.
pub(crate) fn tile_line(ui: &mut egui::Ui, id: impl egui::AsIdSalt, list: &[Tile<'_>]) -> Option<usize> {
    let mut pressed = None;
    ui.push_id(id, |ui| {
        ui.spacing_mut().item_spacing.x = Tokens::get().space_4;
        ui.columns(list.len().max(1), |cells| {
            for (i, (cell, shown)) in cells.iter_mut().zip(list).enumerate() {
                if tile(cell, shown, true, true) {
                    pressed = Some(i);
                }
            }
        });
    });
    pressed
}

/// The words under a picture `width` wide: on one line where they fit, else two smaller ones. On a
/// `small` picture they shrink a little before they are broken.
fn tile_words(ui: &egui::Ui, label: &str, width: f32, ink: egui::Color32, small: bool) -> std::sync::Arc<egui::Galley> {
    let t = Tokens::get();
    let least = t.font_small * 0.8;
    let sizes = if small { [t.font_small, t.font_small * 0.9, least] } else { [t.font_label; 3] };
    for size in sizes {
        let plain = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(size), ink);
        if plain.size().x <= width {
            return plain;
        }
    }
    // Two lines break between words, never inside one: the longest one sets the size.
    let longest = |size: f32| {
        label.split_whitespace().map(|w| ui.painter().layout_no_wrap(w.to_owned(), FontId::proportional(size), ink).size().x).fold(0.0, f32::max)
    };
    let size = if small { least * (width / longest(least).max(1.0)).clamp(0.75, 1.0) } else { t.font_small };
    let mut job = egui::text::LayoutJob::simple(label.to_owned(), FontId::proportional(size), ink, width);
    job.wrap.max_rows = 2;
    if small {
        job.halign = egui::Align::Center;
    }
    ui.painter().layout_job(job)
}

fn tile(ui: &mut egui::Ui, tile: &Tile<'_>, small: bool, able: bool) -> bool {
    let on = tile.on;
    let t = Tokens::get();
    let icon = if small { t.space_16 * 2.0 } else { t.space_24 + t.space_16 };
    let size = vec2(ui.available_width(), icon + t.font_small * 2.0 + if small { t.space_4 } else { t.space_12 });
    let (rect, response) = ui.allocate_exact_size(size, if able { egui::Sense::click() } else { egui::Sense::hover() });
    let fill = if on {
        t.selected_bg
    } else if able && response.hovered() {
        t.hover
    } else {
        t.control_fill
    };
    let line = if on || response.has_focus() { t.form_primary } else { t.control_border };
    ui.painter().rect(rect, t.control_radius, fill, t.control_border_stroke(line), egui::StrokeKind::Inside);
    let above = if small { t.space_2 } else { t.space_6 };
    let at = Rect::from_center_size(pos2(rect.center().x, rect.top() + above + icon / 2.0), vec2(icon, icon));
    match tile.art {
        Art::Icon(icon) => solidcraft_ui_kit::tint::icon(ui.painter(), at, icon, 1.0),
        Art::Drawn(draw) => draw(ui.painter(), at),
    }
    let words = Rect::from_min_max(pos2(rect.left() + t.space_2, at.bottom()), rect.right_bottom() - vec2(t.space_2, t.space_2));
    let ink = if on { t.selected_ink } else { t.form_ink };
    let label = tile_words(ui, tile.label, words.width(), ink, small);
    // By the drawn middle: words laid out about their own middle start left of it.
    let corner = words.center() - label.rect.center().to_vec2();
    ui.painter().with_clip_rect(words.intersect(ui.clip_rect())).galley(corner, label, ink);
    if !able {
        ui.painter().rect_filled(rect, t.control_radius, t.control_fill.gamma_multiply(0.7));
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, able && ui.is_enabled(), on, tile.label));
    crate::scenario::publish_target(&tile.target, rect);
    response.backing_on_hover_text(tile.about).clicked()
}

/// A form's head: its picture, then what `add` draws beside it (the name to type over, and a line
/// under it). What `add` draws has its own fixed id, so a line that comes and goes above the form
/// leaves the cursor in the name.
pub(crate) fn head<R>(ui: &mut egui::Ui, icon: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let t = Tokens::get();
    let side = ui_kit::row_height() * 2.0;
    let known_by = ui.scope_id().with("cam_form_head");
    let out = ui
        .horizontal_top(|ui| {
            let (at, _) = ui.allocate_exact_size(vec2(side * 0.8, side), egui::Sense::hover());
            let shown = Rect::from_center_size(at.center(), vec2(side * 0.75, side * 0.75));
            solidcraft_ui_kit::tint::icon(ui.painter(), shown, icon, 1.0);
            ui.vertical(|ui| ui.scope_builder(egui::UiBuilder::new().scope_id(known_by), add).inner).inner
        })
        .inner;
    ui.add_space(t.space_2);
    out
}

/// The line under a head's name: what the form is of, and one button at the right. True when
/// that was pressed.
pub(crate) fn head_line(ui: &mut egui::Ui, subtitle: &str, button: &str, icon: &str, help: &str, target: &str) -> bool {
    let mut pressed = false;
    let mut press = |ui: &mut egui::Ui| {
        let drawn = ui_kit::icon_label_button(ui, button, icon, true, false);
        crate::scenario::publish_target(target, drawn.rect);
        pressed = drawn.backing_on_hover_text(help).clicked();
    };
    // Side by side where both fit; in a narrow panel the button goes under the words.
    let need = ui_kit::icon_label_width(ui, subtitle, None, false) + ui_kit::icon_label_width(ui, button, Some(icon), false);
    if need + Tokens::get().space_8 <= ui.available_width() {
        ui.horizontal(|ui| {
            ui_kit::text(ui, subtitle, ui_kit::Text::Inline);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), press);
        });
    } else {
        ui_kit::text(ui, subtitle, ui_kit::Text::Inline);
        press(ui);
    }
    pressed
}

/// A section's heading, set off from the rows above it.
pub(crate) fn section(ui: &mut egui::Ui, words: &str) {
    section_with_tip(ui, words, "");
}

/// [`section`] with what the pointer over the heading says: a panel holds values and warnings, and
/// what explains them is in the hover (George, 2026-12-23: "we dont need the extra text").
pub(crate) fn section_with_tip(ui: &mut egui::Ui, words: &str, tip: &str) {
    ui.add_space(Tokens::get().space_8);
    let at = ui.scope(|ui| ui_kit::section_heading(ui, words)).response.rect;
    if !tip.is_empty() {
        ui.interact(at, ui.scope_id().with(("cam_section_tip", words)), egui::Sense::hover()).backing_on_hover_text(tip);
    }
    crate::scenario::publish_target(&format!("cam:op-section:{words}"), at);
}

/// A row's control with small picture buttons at its end: `add` draws the control in the room left.
/// Each button is its picture, its name and words, and whether it is lit; the place of the one
/// pressed.
pub(crate) fn with_ends<R>(ui: &mut egui::Ui, ends: &[End<'_>], add: impl FnOnce(&mut egui::Ui) -> R) -> (R, Option<usize>) {
    let t = Tokens::get();
    let all = ui.max_rect();
    let side = all.height().min(all.width() / (ends.len() as f32 + 1.0));
    let room = (side + t.space_4) * ends.len() as f32;
    let field = Rect::from_min_max(all.min, pos2((all.right() - room).max(all.left()), all.bottom()));
    let out = ui.scope_builder(egui::UiBuilder::new().max_rect(field), add).inner;
    let mut pressed = None;
    for (i, end) in ends.iter().enumerate() {
        let left = field.right() + t.space_4 + (side + t.space_4) * i as f32;
        let at = Rect::from_min_size(pos2(left, all.top()), vec2(side, side));
        if end.on {
            ui.painter().rect_filled(at, t.control_radius, t.selected_bg);
        }
        let ink = end.on.then_some(t.selected_ink);
        let button = ui.push_id(("row_end", end.target), |ui| ui_kit::icon_button_colored(ui, at, end.icon, end.help, ink)).inner;
        crate::scenario::publish_target(end.target, at);
        if button.clicked() {
            pressed = Some(i);
        }
    }
    (out, pressed)
}

/// A small picture button at a row's end ([`with_ends`]).
pub(crate) struct End<'a> {
    pub icon: &'a str,
    pub help: &'a str,
    pub on: bool,
    /// Its name for the control channel.
    pub target: &'a str,
}

/// Two boxes side by side, each label over its box.
pub(crate) fn pair<T>(ui: &mut egui::Ui, ctx: &mut T, left: impl FnOnce(&mut egui::Ui, &mut T), right: impl FnOnce(&mut egui::Ui, &mut T)) {
    ui_kit::with_labels_above(ui, |ui| {
        ui.columns(2, |cells| {
            if let [a, b] = cells {
                left(a, ctx);
                right(b, ctx);
            }
        });
    });
}

/// `N` boxes in one line, each label over its box; `add` draws the one asked for.
pub(crate) fn in_line<const N: usize>(ui: &mut egui::Ui, mut add: impl FnMut(&mut egui::Ui, usize)) {
    ui_kit::with_labels_above(ui, |ui| {
        ui.columns(N, |cells| {
            for (k, cell) in cells.iter_mut().enumerate() {
                add(cell, k);
            }
        });
    });
}

/// Whether the box with the keyboard is in `rect`.
fn has_keyboard(ui: &egui::Ui, rect: Rect) -> bool {
    ui.ctx().memory(|m| m.focused()).and_then(|f| ui.ctx().read_response(f)).is_some_and(|r| rect.contains(r.rect.center()))
}

/// Draws `add` under a name of its own (`salt`): its boxes are the same ones whatever comes or goes
/// over them, so a line that appears while a number is typed doesn't end the typing.
pub(crate) fn kept<R>(ui: &mut egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.scope_id().with(("cam_kept", egui::Id::unique(salt)));
    ui.scope_builder(egui::UiBuilder::new().scope_id(id), add).inner
}

/// Draw `row`; true while its box has the keyboard.
pub(crate) fn typed_in<R>(ui: &mut egui::Ui, row: impl FnOnce(&mut egui::Ui) -> R) -> bool {
    let drawn = ui.scope(row);
    has_keyboard(ui, drawn.response.rect)
}

/// Draw `row` and note `dim` as the lit one while the pointer is on it or its box has the keyboard.
pub(crate) fn watch<D: Copy, R>(ui: &mut egui::Ui, hot: &mut Option<D>, dim: D, row: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let drawn = ui.scope(row);
    let rect = drawn.response.rect;
    let typing = has_keyboard(ui, rect);
    // The box being typed in stays lit while the pointer rests on another.
    if typing || (hot.is_none() && ui.rect_contains_pointer(rect)) {
        *hot = Some(dim);
    }
    drawn.inner
}

/// The narrowest form that has the picture beside its boxes; a narrower one has it over them, and
/// so has a wider one whose rows' names would be cut short beside it (George, 2026-12-24).
const BESIDE: f32 = 330.0;

/// The boxes `add` draws beside the picture they size, which `paint` draws after them with the
/// lit box.
pub(crate) fn beside_picture<C, D, R>(
    ui: &mut egui::Ui,
    ctx: &mut C,
    target: &str,
    add: impl FnOnce(&mut egui::Ui, &mut C, &mut Option<D>) -> R,
    paint: impl FnOnce(&egui::Ui, &C, Rect, Option<D>),
) -> R {
    let t = Tokens::get();
    let mut hot = None;
    let width = ui.available_width();
    let wide = (width * 0.34).min(190.0);
    let rows = ui.scope_id().with(("cam_beside_rows", target));
    let beside = |need: Option<f32>| width >= BESIDE && need.is_none_or(|need| need <= width - wide - t.space_8);
    let was = beside(ui_kit::rows_need(ui, rows));
    // The same boxes beside the picture as under it.
    let known = rows.with("cam_kept");
    let add = |ui: &mut egui::Ui, ctx: &mut C, hot: &mut Option<D>| {
        ui.scope_builder(egui::UiBuilder::new().scope_id(known), |ui| ui_kit::with_rows_measured(ui, rows, |ui| add(ui, ctx, hot))).inner
    };
    let (pic, out) = if was {
        let top = ui.next_widget_position();
        let area = Rect::from_min_max(pos2(top.x + wide + t.space_8, top.y), pos2(top.x + width, f32::INFINITY));
        let drawn = ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| add(ui, ctx, &mut hot));
        let tall = drawn.response.rect.height().clamp(ui_kit::row_height() * 4.0, 230.0);
        let bottom = drawn.response.rect.bottom().max(top.y + tall);
        ui.advance_cursor_after_rect(Rect::from_min_max(top, pos2(top.x + width, bottom)));
        (Rect::from_min_size(top, vec2(wide, tall)), drawn.inner)
    } else {
        let (pic, _) = ui.allocate_exact_size(vec2(width, ui_kit::row_height() * 4.0), egui::Sense::hover());
        (pic, add(ui, ctx, &mut hot))
    };
    // Rows not seen before, or changed: drawn again before they are shown.
    if beside(ui_kit::rows_need(ui, rows)) != was {
        ui.ctx().request_discard("the rows' names fit beside the picture or no longer do");
    }
    paint(ui, ctx, pic, hot);
    crate::scenario::publish_target(target, pic);
    out
}

/// The mark on a box that follows the part, the stock or the fixture until it is typed in.
pub(crate) fn follows(tip: &str) -> ui_kit::RowMark<'_> {
    ui_kit::RowMark { icon: "link", tip, button: false }
}

/// A closed fold's line: the settings most often looked for in it, with their values.
pub(crate) fn more_line(rows: &[(&str, &str)]) -> String {
    rows.iter().map(|(label, value)| format!("{label} {value}")).collect::<Vec<_>>().join(" · ")
}
